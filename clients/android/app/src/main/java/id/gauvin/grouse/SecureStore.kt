// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.content.Context
import android.content.SharedPreferences
import android.util.Log
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import java.security.GeneralSecurityException

/**
 * Pure classification of an EncryptedSharedPreferences / Keystore failure.
 *
 * Wiping `goose_secure` throws away the X-Secret-Key AND the iroh device identity, so it is
 * only justified when the exception positively identifies a lost keyset: a permanently
 * invalidated/expired key, an unrecoverable entry, or a ciphertext integrity failure.
 * A generic `GeneralSecurityException` (Keystore busy, I/O hiccup, bad state) may be
 * transient — keep the file and surface a retryable failure instead of nuking the key.
 * The class-name and phrase checks are deliberately narrow; a broad message match here
 * would quietly de-pair the device on every Keystore hiccup.
 */
internal fun isUnrecoverableKeysetFailure(error: Throwable): Boolean {
    val unrecoverableTypes = setOf(
        "KeyPermanentlyInvalidatedException",
        "KeyExpiredException",
        "UnrecoverableKeyException",
        "UnrecoverableEntryException",
        "AEADBadTagException",
    )
    val unrecoverablePhrases = listOf(
        "permanently invalidated", "key invalidated", "key was invalidated",
        "key has been invalidated", "unrecoverable key",
    )
    val seen = java.util.Collections.newSetFromMap(
        java.util.IdentityHashMap<Throwable, Boolean>())
    var cause: Throwable? = error
    while (cause != null && seen.add(cause)) {
        if (cause.javaClass.simpleName in unrecoverableTypes) return true
        val message = cause.message?.lowercase().orEmpty()
        if (unrecoverablePhrases.any { message.contains(it) }) return true
        cause = cause.cause
    }
    return false
}

/** The port the app connects to when prefs hold [stored]. Explicit values (including
 *  3284/3285) are returned verbatim; only an absent value falls back to the wss default.
 *  Kept as a pure rule so the "saved port is never rewritten" contract is unit-tested
 *  without Android prefs (grouse#100). */
internal fun portOrDefault(stored: String?): String = stored ?: "443"

/**
 * Persisted app state. Non-secret config lives in plain SharedPreferences; the X-Secret-Key
 * (which can drive an RCE-capable agent) lives in Keystore-backed EncryptedSharedPreferences.
 */
class SecureStore(context: Context) {
    private val app = context.applicationContext
    private val cfg: SharedPreferences = app.getSharedPreferences("goose", Context.MODE_PRIVATE)

    private val secure: SharedPreferences by lazy { openSecure() }

    private fun openSecure(): SharedPreferences {
        fun create(): SharedPreferences {
            val masterKey = MasterKey.Builder(app)
                .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
                .build()
            return EncryptedSharedPreferences.create(
                app, "goose_secure", masterKey,
                EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
                EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM,
            )
        }
        // Only a POSITIVELY identified unrecoverable keyset justifies wiping the store: the
        // app must then re-onboard because the Keystore key behind the encrypted prefs is gone
        // (e.g. data restored to a different device). A generic GeneralSecurityException may be
        // a transient Keystore error — keep the file and let the caller retry/surface it.
        return try {
            create()
        } catch (e: GeneralSecurityException) {
            if (!isUnrecoverableKeysetFailure(e)) {
                Log.e(TAG, "goose_secure open failed (transient); keeping store", e)
                throw e
            }
            Log.w(TAG, "goose_secure keyset unrecoverable; resetting store", e)
            app.deleteSharedPreferences("goose_secure")
            create()
        } catch (e: Exception) {
            // Non-Keystore failure (disk I/O, bad state) — never destroy the key here.
            Log.e(TAG, "goose_secure open failed; keeping store", e)
            throw e
        }
    }

    private companion object { const val TAG = "SecureStore" }

    init {
        // One-time migration: the POC stored the key in plaintext "goose" prefs.
        val legacy = cfg.getString("key", null)
        if (!legacy.isNullOrBlank() && secure.getString("key", null).isNullOrBlank()) {
            secure.edit().putString("key", legacy).apply()
            cfg.edit().remove("key").apply()
        }
        // The UnifiedPush endpoint is a BEARER CAPABILITY: anyone holding it can POST
        // arbitrary pushes to this device. It used to live in the plain, cloud-backed
        // "goose" prefs; move old installs' value into the encrypted store once and drop
        // the plaintext copy. goose_secure.xml is already excluded from both backup rule
        // sets, so the endpoint goes with the key and the iroh identity.
        val legacyEndpoint = cfg.getString("push_endpoint", null)
        if (!legacyEndpoint.isNullOrBlank() && secure.getString("push_endpoint", null) == null) {
            secure.edit().putString("push_endpoint", legacyEndpoint).apply()
        }
        if (legacyEndpoint != null) cfg.edit().remove("push_endpoint").apply()
        // The port is USER STATE and is never rewritten on startup (grouse#100). The old
        // 3285 -> 3284 -> 443 rewrites ran on every launch, so an explicitly saved 3284
        // (goose serve --tls's own default) or 3285 was reset to 443 on every cold start
        // and the app looped on connection refused. The 443 fallback is in `port`'s getter
        // only, so an unset value still gets the hosted wss default.
        // The per-provider known_models cache is GONE (2026-07-25). Models are fetched live
        // from the server on every connect and held in memory only -- see
        // ConnectionManager's supportedModels handling. Two one-time migrations used to live
        // here (flat -> per-provider split, then a cross-provider sanitize); both existed
        // purely to repair a cache that should never have been persistent, so they went with
        // it. Drop the dead keys so an upgraded install doesn't carry them forever.
        cfg.edit()
            .remove("known_models")
            .remove("known_models_openai")
            .remove("known_models_openrouter")
            .remove("known_models_sanitized")
            .apply()
        // Per-session-type extension profiles are GONE (2026-07-25) -- see the note in
        // ConnectionManager. Goose defines exactly two scopes (global config.yaml, and
        // session-scoped add/remove); a third layer keyed on session type just gave "what tools does
        // this chat have" a third owner. Drop its keys so they don't linger in prefs forever.
        // The per-voice-turn model override is GONE (2026-08-01) -- it was a third place to set
        // a model, kept only to dodge self-hosted latency, and the default chat model is a fast
        // cloud one now. Clear it so an upgraded install cannot keep an override with no UI.
        cfg.edit().remove("voice_provider").remove("voice_model")
            // The Assistant thread's own approval policy is gone with it (2026-08-01): goose's
            // mode is the only permission control now, set in the thread like any other chat.
            .remove("assistant_actions").apply()
        cfg.edit().apply {
            for (k in listOf("assistant", "chat", "code")) {
                remove("profile_${k}_on")
                remove("profile_${k}_ext")
            }
        }.apply()
    }

    var host: String
        get() = cfg.getString("host", "192.168.1.") ?: "192.168.1."
        set(v) = cfg.edit().putString("host", v).apply()

    var port: String
        // 443 is the wss default for the hosted setup (goose.gauvin.id forwards 443). It is
        // ONLY the default: 3284 is a valid explicit TLS port (`goose serve --tls` uses it),
        // so whatever is stored — 3284, 3285, or anything else — comes back verbatim.
        get() = portOrDefault(cfg.getString("port", null))
        set(v) = cfg.edit().putString("port", v).apply()

    var dynamicColor: Boolean
        get() = cfg.getBoolean("dynamic_color", true)
        set(v) = cfg.edit().putBoolean("dynamic_color", v).apply()

    /** Preference for the biometric app lock. Default OFF — the transport is tailnet-only and
     *  the lock is friction most users don't want; opt in from Settings › Security. Only takes
     *  effect when the device actually has a strong biometric enrolled (Biometric.available);
     *  a PIN/pattern-only device is not gated, because a CryptoObject cannot be combined with
     *  device-credential auth.
     *
     *  This flag does NOT itself gate stored-key reuse. MainActivity prompts (with a Keystore
     *  CryptoObject) and reports the result to ConnectionManager.setUnlocked; the manager's
     *  lock gate is the enforcement point that rejects agent intents and prevents a reconnect
     *  with the stored key while the screen is locked. */
    var biometricLock: Boolean
        get() = cfg.getBoolean("biometric_lock", false)
        set(v) = cfg.edit().putBoolean("biometric_lock", v).apply()

    /** Show goose's full provider catalog vs. just the configured ones. */
    var showAllProviders: Boolean
        get() = cfg.getBoolean("show_all_providers", false)
        set(v) = cfg.edit().putBoolean("show_all_providers", v).apply()

    /** Convert an attached image to a text description before sending it, instead of putting the
     *  image itself in the prompt.
     *
     *  OFF by default, because the imagegate proxy on the server now does exactly this for every
     *  request that passes through it -- for this app, for Goose Desktop, and for the scheduled
     *  recipes alike, which one client doing it for itself cannot. Turn this on only when
     *  talking to a goose whose traffic does NOT go through that proxy; with the proxy in place
     *  it just does the same work a second time, more slowly, before the message is even sent. */
    /** Absolute directory new sessions are created in. goose validates that session/new's cwd
     *  is absolute and refuses anything else, and it has no notion of a per-user default, so
     *  this is asked for at connect time rather than guessed. */
    var workingDir: String
        get() = cfg.getString("working_dir", "") ?: ""
        set(v) = cfg.edit().putString("working_dir", v.trim().trimEnd('/')).apply()

    // ---- Transport security (S-RC-1) ---------------------------------------
    // The core verifies the server chain + hostname against WebPKI by default
    // (accept_invalid_certs = false). These let a self-signed tailnet host opt
    // out, or a private CA be trusted explicitly.
    var verifyTls: Boolean
        get() = cfg.getBoolean("verify_tls", true)
        set(v) = cfg.edit().putBoolean("verify_tls", v).apply()

    var caCertPem: String
        get() = cfg.getString("ca_cert_pem", "") ?: ""
        set(v) = cfg.edit().putString("ca_cert_pem", v.trim()).apply()

    /** Last opened session, so a notification reply after process death can resume it. */
    var lastSessionId: String?
        get() = cfg.getString("last_session", null)
        set(v) = cfg.edit().putString("last_session", v).apply()

    /** Last `_goose/unstable/sources/list` projects reply (raw JSON), so the drawer
     *  renders project names before the first live fetch on cold start. */
    var projectsCache: String
        get() = cfg.getString("projects_cache", "") ?: ""
        set(v) = cfg.edit().putString("projects_cache", v).apply()

    /** Remembered extension-key -> full tool catalogue (see Wire.encodeToolCatalog),
     *  so "does this row have >=2 sub-tools?" survives process death. Without it
     *  every cold start re-arrowed every row, peeked or not. */
    var toolCatalogCache: String
        get() = cfg.getString("tool_catalog_cache", "") ?: ""
        set(v) = cfg.edit().putString("tool_catalog_cache", v).apply()

    /** Per-session pinned MCP-App (one appKey per session), so a docked dashboard survives
     *  process death. See Wire.parsePinnedApps/encodePinnedApps for the on-disk shape. */
    var pinnedApps: Map<String, String>
        get() = parsePinnedApps(cfg.getString("pinned_apps", "") ?: "")
        set(v) = cfg.edit().putString("pinned_apps", encodePinnedApps(v)).apply()

    /** Fetched MCP-App templates, appKey -> HTML (Wire.parseAppTemplates). Persisted so a
     *  pinned app paints on a cold start instead of racing the session's activation. */
    var appTemplates: Map<String, String>
        get() = parseAppTemplates(cfg.getString("app_templates", "") ?: "")
        set(v) = cfg.edit().putString("app_templates", encodeAppTemplates(v)).apply()

    /** Last known cwd PER session id, merged from every session/list and every open. The resume
     *  path MUST hand session/load the session's REAL cwd — a wrong value silently REWRITES the
     *  session's working_dir server-side. The old global last_session_cwd fallback ("wrong here
     *  just means a stale guess, never a crash") did exactly that on 2026-07-27: a cold-start
     *  assistant open inherited the previous chat's project cwd and re-homed the assistant
     *  thread into /workspace/Cooking. Newline-delimited "id<TAB>cwd", newest first, capped. */
    fun sessionCwd(id: String): String? =
        (cfg.getString("session_cwds", "") ?: "").split("\n")
            .firstOrNull { it.substringBefore("\t") == id }
            ?.substringAfter("\t")?.takeIf { it.isNotBlank() }

    fun rememberSessionCwds(entries: List<Pair<String, String>>) {
        val fresh = entries.filter { it.first.isNotBlank() && it.second.isNotBlank() }
        if (fresh.isEmpty()) return
        val freshIds = fresh.map { it.first }.toSet()
        val kept = (cfg.getString("session_cwds", "") ?: "").split("\n")
            .filter { it.isNotBlank() && it.substringBefore("\t") !in freshIds }
        val next = (fresh.map { "${it.first}\t${it.second}" } + kept).take(200)
        cfg.edit().putString("session_cwds", next.joinToString("\n")).apply()
    }

    // recentWorkspaceProjects was REMOVED 2026-08-01 along with the drawer that read it. Projects
    // now come from the server (sources/list); a locally-remembered list of typed names could
    // only ever drift from it, and did -- "Media" survived its sessions, its directory and its
    // server entry because this cache still held the string. The stale preference key is left on
    // device deliberately: nothing reads it, and clearing it would be a migration for no gain.

    // --- Server-side speech (LocalAI) ---------------------------------------------------
    // Android's own SpeechRecognizer/TextToSpeech stay the default: no network, streaming partials,
    // works offline. These opt into the box's own models instead -- Kokoro sounds far better than
    // the stock Android voice, and Whisper transcribes better than on-device recognition. LocalAI
    // publishes 0.0.0.0:8080 so the phone reaches it directly; goose is not in this path.

    /** Whether each run of tool calls gets a short model-written label at the end of a turn
     *  (issue #13). One small inference per turn, on a hidden session; off keeps the label the
     *  run's own thinking gives. On by default. */
    var runSummaries: Boolean
        get() = cfg.getBoolean("run_summaries", true)
        set(v) = cfg.edit().putBoolean("run_summaries", v).apply()

    /** Whether every DEV-session turn is reviewed by a second model call (the advisor).
     *  GLOBAL, not per chat: "my dev chats get a second opinion" is how you work, not a
     *  property of one conversation. Off by default — each review is a real inference. */
    var advisor: Boolean
        get() = cfg.getBoolean("advisor", false)
        set(v) = cfg.edit().putBoolean("advisor", v).apply()

    /** Whether attached images are downscaled to a generous long edge (1600 px)
     *  before they ride a prompt. A phone camera photo otherwise re-sends
     *  megabytes of base64 with every turn of history. On by default; the
     *  core applies the policy, the app only stores the toggle. */
    var rescaleImages: Boolean
        get() = cfg.getBoolean("image_rescale", true)
        set(v) = cfg.edit().putBoolean("image_rescale", v).apply()

    /** Developer diagnostics: the turn log (long-press the chat title) and the
     *  idle-turn readout beside the typing dots. Off by default — the log is
     *  unescaped internal state (wire stages, run ids, panic text) that means
     *  nothing to a normal user. The desktop exposes the same surface behind the
     *  same switch. */
    var debugTools: Boolean
        get() = cfg.getBoolean("debug_tools", false)
        set(v) = cfg.edit().putBoolean("debug_tools", v).apply()

    /** Which goose dictation provider push-to-talk transcribes with. "openai" is the
     *  provider repointed at the box's own STT server; the enum is goose's, not ours. */    var dictationProvider: String
        get() = cfg.getString("dictation_provider", "openai") ?: "openai"
        set(v) = cfg.edit().putString("dictation_provider", v).apply()
    /** Models the user has confirmed DO accept images, by sending anyway past the warning.
     *  isLikelyVisionModel() is a substring heuristic over model names and cannot be right in
     *  general -- it missed Qwen3.6-35B-A3B, which is vision-capable via its mmproj, and every
     *  model rename invalidates it again. So the user's own answer is recorded and wins. */
    fun visionOk(model: String): Boolean =
        model.isNotBlank() && model in (cfg.getStringSet("vision_ok", emptySet()) ?: emptySet())
    fun markVisionOk(model: String) {
        if (model.isBlank()) return
        val next = HashSet(cfg.getStringSet("vision_ok", emptySet()) ?: emptySet()); next.add(model)
        cfg.edit().putStringSet("vision_ok", next).apply()
    }

    /** When the last proactive briefing push arrived (epoch millis) — shown on the Assistant status. */
    var lastBriefingAt: Long
        get() = cfg.getLong("last_briefing_at", 0L)
        set(v) = cfg.edit().putLong("last_briefing_at", v).apply()

    /** The text of the last proactive briefing push — the day's headline, shown on the status card. */
    var lastBriefingText: String
        get() = cfg.getString("last_briefing_text", "") ?: ""
        set(v) = cfg.edit().putString("last_briefing_text", v).apply()

    // --- UnifiedPush ---
    /** Whether the user has turned push on (drives register/refresh). */
    var pushEnabled: Boolean
        get() = cfg.getBoolean("push_on", false)
        set(v) = cfg.edit().putBoolean("push_on", v).apply()

    /** The distributor-issued endpoint URL the server POSTs to. Set by GoosePushService.
     *  A bearer capability, so it lives with secretKey/roamIdentity in the encrypted
     *  (backup-excluded) store, not in the plain prefs where old builds kept it. */
    var pushEndpoint: String
        get() = secure.getString("push_endpoint", "") ?: ""
        set(v) {
            secure.edit().putString("push_endpoint", v).apply()
            cfg.edit().remove("push_endpoint").apply()   // never leave a plaintext copy behind
        }

    /** The session id this device is awaiting a finished-turn nudge for (turn-push filtering). */
    var pendingPushSessionId: String?
        get() = cfg.getString("pending_push_session", null)
        set(v) = cfg.edit().putString("pending_push_session", v).apply()

    /** Whether the one-time "this is your assistant" hint has been dismissed. */
    var assistantHintSeen: Boolean
        get() = cfg.getBoolean("assistant_hint_seen", false)
        set(v) = cfg.edit().putBoolean("assistant_hint_seen", v).apply()

    /** Cached id of the goose-assistant thread so the app can land on it directly at startup. */
    var assistantSessionId: String?
        get() = cfg.getString("assistant_session", null)
        set(v) = cfg.edit().putString("assistant_session", v).apply()

    /** Master switch for every assistant feature — the drawer entry, landing on the thread at
     *  startup, and the Assistant settings screen. OFF BY DEFAULT, deliberately.
     *
     *  The "Assistant" is one persistent thread named by ASSISTANT_TITLE, kept fed by scheduled
     *  recipes that run server-side. That is a setup a particular server has, not something a
     *  stock `goose serve` provides: on a server without those jobs the drawer entry opens a
     *  thread nothing ever writes to, and the briefing-health indicator reads permanently stale.
     *  Defaulting it off means a fresh install against any goose server is a plain chat client
     *  and nothing is broken-looking; turning it on is an explicit choice by someone who knows
     *  they have the jobs. */
    /**
     * The boundary between "a goose client" and "grouse": everything this app adds that stock
     * goose does not have (docs/NON_STANDARD.md). ON by default so an existing install keeps
     * what it had; turning it off leaves the assistant stack, the advisor, the tool-run labels
     * and the grouse session tags all off at the core, and hides their entry points here.
     */
    var features: Boolean
        get() = cfg.getBoolean("features", true)
        set(v) = cfg.edit().putBoolean("features", v).apply()

    /** Sub-switch under [features]: the versioned grouse-tools MCP contract.
     *  ON by default so an upgrade keeps file transfer, push and My Day working. */
    var grouseTools: Boolean
        get() = cfg.getBoolean("grouse_tools", true)
        set(v) = cfg.edit().putBoolean("grouse_tools", v).apply()

    /** Opt in to project memory and versioned project instructions. OFF preserves
     *  the legacy Goose project behavior until the client explicitly enables it. */
    var projectsEnabled: Boolean
        get() = cfg.getBoolean("projects_enabled", false)
        set(v) = cfg.edit().putBoolean("projects_enabled", v).apply()

    /** Sub-switch under [features]: the assistant stack (My Day, threads, the Assistant chat). */
    var assistantEnabled: Boolean
        get() = cfg.getBoolean("assistant_enabled", false)
        set(v) = cfg.edit().putBoolean("assistant_enabled", v).apply()


    /** Real model slugs we've seen active, scoped PER PROVIDER (goose hides non-featured models
     *  like z-ai/glm-5.2). Provider-scoping stops LocalAI models leaking into the OpenRouter list
     *  and vice-versa. */

    fun savedOptions(ids: List<String>): Map<String, String> =
        ids.mapNotNull { id -> cfg.getString("opt_$id", null)?.let { id to it } }.toMap()

    fun saveOption(id: String, value: String) = cfg.edit().putString("opt_$id", value).apply()

    var secretKey: String
        get() = secure.getString("key", "") ?: ""
        set(v) = secure.edit().putString("key", v).apply()

    fun hasKey(): Boolean = secretKey.isNotBlank()

    // ---- Roam (direct iroh pairing) ----
    // The iroh secret key is as sensitive as the X-Secret-Key: it IS the
    // device's identity to every paired host, so it lives in the encrypted
    // store. Peers' cards are public key material (meant to be shared), so
    // they sit in plain prefs as name -> ConnectionCard-encode string.

    var roamIdentity: String?
        get() = secure.getString("roam_identity", null)
        set(v) { secure.edit().putString("roam_identity", v).apply() }

    var roamPeers: Map<String, String>
        get() = runCatching {
            org.json.JSONObject(cfg.getString("roam_peers", "{}") ?: "{}")
                .let { o -> o.keys().asSequence().associateWith { o.getString(it) } }
        }.getOrDefault(emptyMap())
        set(v) = cfg.edit().putString("roam_peers",
            org.json.JSONObject(v).toString()).apply()
    var roamEnabled: Boolean
        get() = cfg.getBoolean("roam_enabled", false)
        set(v) = cfg.edit().putBoolean("roam_enabled", v).apply()

    // --- Sidebar ------------------------------------------------------------
    // The drawer's expansion is the user's own state, remembered across launches so the
    // sidebar opens the way it was left instead of resetting to "everything expanded".

    /** The PROJECTS section's collapsed state — the master toggle above the project cards. */
    var projectsCollapsed: Boolean
        get() = cfg.getBoolean("projects_collapsed", false)
        set(v) = cfg.edit().putBoolean("projects_collapsed", v).apply()

    /** Project ids whose cards the user expanded in the drawer. */
    var expandedProjects: Set<String>
        get() = cfg.getStringSet("expanded_projects", emptySet()) ?: emptySet()
        set(v) = cfg.edit().putStringSet("expanded_projects", v).apply()

}
