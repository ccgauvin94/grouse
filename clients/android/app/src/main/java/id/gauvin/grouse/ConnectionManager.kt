// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import java.util.UUID
import kotlin.concurrent.thread
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import uniffi.grouse_core.ActiveWork
import uniffi.grouse_core.Artifact
import uniffi.grouse_core.TimelineRow
import uniffi.grouse_core.ConfigOption as CoreConfigOption
import uniffi.grouse_core.ConnectionStatus
import uniffi.grouse_core.EndpointCapabilities
import uniffi.grouse_core.ElicitationRequest
import uniffi.grouse_core.Core
import uniffi.grouse_core.CoreListener
import uniffi.grouse_core.SlashCommand
import uniffi.grouse_core.NotifyContext
import uniffi.grouse_core.PushEnvelope
import uniffi.grouse_core.PushKind
import uniffi.grouse_core.RefreshMode
import uniffi.grouse_core.decideNotifyRun
import uniffi.grouse_core.GrouseUnstable
import uniffi.grouse_core.GrouseUnstableListener
import uniffi.grouse_core.Item
import uniffi.grouse_core.ItemKind
import uniffi.grouse_core.PermissionOutcome
import uniffi.grouse_core.PermissionRequest
import uniffi.grouse_core.ProjectSummary
import uniffi.grouse_core.Prompt
import uniffi.grouse_core.PromptBlock
import uniffi.grouse_core.SendExpect
import uniffi.grouse_core.ServerConfig
import uniffi.grouse_core.SessionSummary
import uniffi.grouse_core.TranscriptOp
import uniffi.grouse_roam_core.cardFingerprint
import uniffi.grouse_roam_core.identityGenerate
import uniffi.grouse_roam_core.identityPublicKey

/** Items per drain page when a hard refresh pulls the history back in; the core
 *  emits one batch + a Window per call. */
private const val HISTORY_DRAIN_BATCH = 400

/** How long a tapped chat may show nothing before it shows a spinner. The core
 *  paints a cached chat within milliseconds, so only an uncached open lasts this long. */
private const val OPEN_SPINNER_DELAY_MS = 300L

/** Upper bound on holding a repaint's rows for its closing Window. The core sends
 *  Reset, rows, Window back to back; this only covers a Window that never comes. */
private const val REPAINT_FLUSH_MS = 250L
/** How many recently left chats keep their painted rows in memory (see [ConnectionManager.shelf]). */
private const val SHELF_CHATS = 6

/** The three drawer session categories. See ConnectionManager.sessionKind(). */
enum class SessionKind { ASSISTANT, CHAT, CODE }

/** The client's view of the CORE's `SessionOwner`. Kept independent of the generated
 *  record so the pure classification can be tested with no native library: the core's
 *  `kind` may be a generated enum (its `toString()` is what we classify) or a plain
 *  string on an older binding, and `label` is the peer nickname for a roam session. */
enum class OwnerKind { MAIN, PEER }
data class OwnerView(val kind: OwnerKind, val peer: String?)

/** One pending server request, held by ID rather than by a single `firstOrNull()` slot.
 *  A second permission/form while the first sheet is open must not overwrite it, and an
 *  answer must go to the connection that raised THAT request. The core supplies the owner
 *  (a wire label) and, for permissions, the session id; we keep both on the row so the
 *  prompt can name the chat/wire instead of asking the user to guess. */
data class PendingPermission(
    val requestId: String,
    val event: AcpEvent.Permission,
    val owner: String,
    val sessionId: String,
) {
    val ownerLabel: String get() = requestOwnerLabel(owner, sessionId)
}

data class PendingElicitation(
    val requestId: String,
    val event: AcpEvent.Elicitation,
    val owner: String,
    /** Display chat id the form belongs to (`roam:<peer>:<id>` for a peer); empty
     *  for recipe parameters (opened from the catalog, not a chat) and for a
     *  server that did not scope its elicitation. */
    val sessionId: String = "",
) {
    val ownerLabel: String get() = requestOwnerLabel(owner, sessionId)
}

/** Whether a pending server request should surface inline in the chat on screen
 *  (its sheet) rather than as a banner elsewhere. A blank session id keeps the
 *  old global-sheet behaviour (older core, recipe parameters): there is no chat
 *  to route to. */
internal fun requestSurfacesInline(
    requestSessionId: String?,
    shownSessionId: String?,
    onChatRoute: Boolean,
): Boolean {
    val sid = requestSessionId?.trim().orEmpty()
    if (sid.isEmpty()) return true
    return onChatRoute && sid == shownSessionId
}

/** Bounded FIFO of pending requests keyed by the server's request id. `mutableStateMapOf`
 *  is backed by a LinkedHashMap, so insertion order is the order the server asked in.
 *  The helpers below are deliberately extension functions on a plain MutableMap: the
 *  queue policy is JVM-testable with no Android/Compose/native library. */
private const val MAX_PENDING_REQUESTS = 8

internal fun <T : Any> MutableMap<String, T>.enqueueRequest(id: String, value: T): Boolean {
    if (id.isBlank() || containsKey(id)) return false   // a redelivery must not replace the first
    put(id, value)
    // Cap the surface: a server that spams requests must not grow this queue forever.
    // At the cap the oldest row is evicted; a SECOND request never evicts the first.
    while (size > MAX_PENDING_REQUESTS) {
        val oldest = keys.firstOrNull() ?: break
        remove(oldest)
    }
    return true
}

internal fun <T> MutableMap<String, T>.takeRequest(id: String): T? = remove(id)

internal fun <T> Map<String, T>.oldestRequest(): Pair<String, T>? =
    entries.firstOrNull()?.let { it.key to it.value }

/** A server request id is authoritative; the local counter is only a fallback for a
 *  malformed payload (an empty id would collide every form into one sheet). */
internal fun serverRequestId(raw: String?, prefix: String, sequence: Int): String =
    raw?.takeIf { it.isNotBlank() } ?: "$prefix-$sequence"

/** Human-readable "where did this come from" line for an approval/form prompt. The core's
 *  owner is a wire label (`main`, `roam`, a peer nickname or `roam:<peer>`); the session id
 *  is shown when it is present so two chats on the same peer are distinguishable. Pure so
 *  the format can be tested without a core. */
internal fun requestOwnerLabel(owner: String?, sessionId: String?): String {
    val o = owner?.trim().orEmpty()
    val sid = sessionId?.trim().orEmpty()
    val wire = when {
        o.isEmpty() -> if (sid.startsWith("roam:")) "roam peer" else ""
        o.equals("main", ignoreCase = true) || o.equals("local", ignoreCase = true) ||
            o.equals("host", ignoreCase = true) -> "this device"
        o.equals("roam", ignoreCase = true) || o.equals("peer", ignoreCase = true) ->
            sid.takeIf { it.startsWith("roam:") }
                ?.let { ConnectionManager.Companion.ownerFromId(it).peer }
                ?.let { "peer $it" }
                ?: "roam peer"
        o.startsWith("roam:", ignoreCase = true) -> "peer " + o.substringAfter(':').trim()
        else -> o
    }
    return listOf(wire, sid).filter { it.isNotBlank() }.joinToString(" · ")
}

/** The push-to-talk state machine, surfaced in the composer so the user can see it running. */
enum class VoiceState { IDLE, LISTENING, TRANSCRIBING, SPEAKING }

/** How long the model may stay silent in conversation mode before the loop says so out
 *  loud. Warm turns answer in well under this; the filler is for the cold/slow ones. */
private const val THINKING_FILLER_MS = 900L

/** The agent-facing intents the biometric lock protects. Kept as an enum (not a String) so
 *  every call site names what it is asking for and a JVM test can enumerate the whole surface. */
internal enum class AgentIntent {
    CONNECT,            // socket dial / attach (the stored key rides on this)
    RECONNECT,          // foreground / service-restart / retry-loop redials
    OPEN_SESSION,       // bind a chat, on this wire or a peer's
    NEW_SESSION,        // session/new, including recipes and assistant-thread creation
    SEND,               // prompt, steer, /compact, /clear — anything that starts a turn
    ANSWER_PERMISSION,  // tool approval
    ANSWER_ELICITATION, // forms and recipe parameters
    RELOAD,             // session/load replay of the chat on screen
    ROAM_CONNECT,       // iroh peer dial
    ROAM_SESSION,       // session/new or open on a peer
    THREAD,             // open_thread / reset of the privileged assistant thread
}

/** The ONE lock policy: while the screen is locked, no agent intent is allowed. Pure so the
 *  rule (every intent, both states) can be checked without an Activity or a core. */
internal fun lockPermits(unlocked: Boolean, intent: AgentIntent): Boolean = unlocked

/**
 * Process-scoped owner of the grouse-core connection + chat state. A singleton (not a
 * ViewModel) so it survives navigation/config changes and can later be shared with a
 * background service, share intents, tiles, etc. Compose observes its snapshot state directly.
 *
 * THE MODEL: the Rust core owns the connection, the session list, the active session's
 * transcript, caches, reconnect/backoff, and remote-change resync (CONTRACT). This controller
 * mirrors the core's events into the app's state holders and translates its records into the
 * app DTOs (Dtos.kt). It never reimplements client logic.
 *
 * Threading: the uniffi listeners fire on the core's worker thread; every callback marshals
 * onto the main looper before touching Compose state.
 */
/** How many of a chat's advisor reviews are kept for the dialog. A dev chat can review
 *  every turn; the newest twenty are what anyone would read back. */
private data class ProjectToolCall(
    val sessionId: String,
    val tool: String,
    val arguments: String,
    val onResult: (String, Boolean) -> Unit,
)

class ConnectionManager private constructor(context: Context) {
    val store = SecureStore(context)
    private val appContext = context.applicationContext
    private val notifier = Notifier(context)
    // Starts false: this object is built in GooseApp.onCreate, before any activity exists.
    // A process Android starts only to deliver a push never gets ProcessLifecycleOwner's
    // onStart or onStop, so whatever this starts as is what the push sees. Starting true
    // made every push into such a process count as "the user is looking" and be dropped,
    // which is how a morning of briefings arrived with no notification.
    private var appForeground = false

    // The biometric gate's state, mirrored from MainActivity's Compose flag. A cold start with
    // a stored key and the lock enabled starts LOCKED: nothing may dial or bind before the
    // prompt has actually succeeded. With the lock off (the default) this is always true.
    @Volatile private var unlocked: Boolean = !store.biometricLock || !store.hasKey()

    /** MainActivity reports the biometric outcome here on every change. Setting true is a no-op
     *  beyond the flag: the REJECT policy drops intents at the door, it does not replay them. */
    fun setUnlocked(value: Boolean) {
        unlocked = value
        // A lock screen is a hard stop for the microphone and spoken replies, not
        // merely a gate on new core intents. Posted: `main` may not be initialized
        // when this is first called, and Compose can call it off the main thread.
        if (!value) main.post { stopVoice("locked") }
    }

    /** THE lock gate. Every intent that can open a session, send a prompt or answer a server
     *  request goes through here. POLICY: REJECT while locked — drop it, do not queue it for a
     *  later unlock, and do not open a socket with the stored key. The one deferred action is
     *  the CONNECT the UI re-issues after a successful unlock (connectHome); a queued prompt or
     *  deferred open that predates the lock is never drained while locked either (see the
     *  Ready handler). */
    private fun permitted(intent: AgentIntent): Boolean {
        val ok = lockPermits(unlocked, intent)
        if (!ok) noteApp("app: locked — rejected $intent")
        return ok
    }

    // The last finished turn this app announced. Both delivery paths can see the same turn
    // end — the live connection here, and the operator's sender pushing for it moments
    // later — and the shared policy (core notify.rs) suppresses the second one. In memory
    // only: a process that just started has announced nothing.
    @Volatile private var announcedTurnSession: String? = null
    @Volatile private var announcedTurnAtMs: Long = 0L
    @Volatile private var announcedRunId: String? = null
    private var serviceRunning = false
    /** Bounded re-arms for a foreground-service start the OS refused (see [startService]). */
    private var serviceStartAttempts = 0
    private val serviceRetry = Runnable {
        if (hasWorkToProtect()) startService()
    }
    // Sends that must wait for (re)connect or for the running turn to end — a queue, not one
    // slot, so a second reply while still connecting can't clobber the first. The user bubble is
    // added when queued (in send()).
    //
    // A queued prompt belongs to the chat it was TYPED IN. Entries used to carry no session, so
    // every drain -- this chat's RunEnded, or another chat's Ready -- took the OLDEST entry and
    // sent it into whichever session happened to be current at that instant. Send into a busy
    // chat, switch chats, and the reply streamed into the chat you switched to. It reproduced on
    // roam and ACP alike because the mixer was the queue, not the transport.
    private data class PendingSend(
        val text: String,
        val images: List<ImageBlock>,
        val files: List<FileBlock> = emptyList(),
        val sessionId: String?,
        val id: Long = 0L,
        /** True between a Steer tap and the core proving it landed (its text appears as a
         *  user row) or the turn ending. The row STAYS in the deque while this is set: a
         *  steer that never lands has to come back to the queue, not vanish with the text. */
        val steering: Boolean = false,
    )
    private val pendingSends = ArrayDeque<PendingSend>()
    /** Source of `PendingSend.id`. Assigned in enqueue() so nothing else has to thread one. */
    private var sendSeq = 0L

    /** One parked message, as the composer's queue cards show it. A bare count could not
     *  tell two queued messages apart, and promoting one into the running turn needs an
     *  identity to name it by. */
    data class QueuedSend(
        val id: Long,
        val text: String,
        val attachments: Int,
        /** A steer was fired into the live turn and has not resolved yet — the card keeps
         *  saying so instead of disappearing at the tap (gh #54). */
        val steering: Boolean = false,
    )

    /** THIS chat's parked messages, oldest first (what the cards above the composer render). */
    val queuedSends = mutableStateOf<List<QueuedSend>>(emptyList())

    /** How many prompts are waiting behind the running turn. Mutate the deque ONLY through
     *  enqueue/dequeueFor/clearQueueFor so this can't drift. */
    val queuedCount = mutableStateOf(0)
    /** Depth for ONE chat. The "N queued" chip describes the conversation on screen, so prompts
     *  parked for a different chat are neither counted nor drained here. */
    private fun queuedFor(sessionId: String?): Int = pendingSends.count { it.sessionId == sessionId }
    /** Republish both views of ONE chat's queue: the count and the cards. */
    private fun publishQueue(sessionId: String? = currentSession.value) {
        queuedCount.value = queuedFor(sessionId)
        queuedSends.value = pendingSends.filter { it.sessionId == sessionId }
            .map { QueuedSend(it.id, it.text, it.images.size + it.files.size, it.steering) }
    }
    private fun enqueue(p: PendingSend) {
        pendingSends.add(p.copy(id = ++sendSeq))
        publishQueue()
    }
    /** Pop the oldest prompt belonging to `sessionId`, leaving other chats' entries queued in
     *  order. `null` matches the no-session case (a send typed before any chat was bound). */
    private fun dequeueFor(sessionId: String?): PendingSend? {
        val i = pendingSends.indexOfFirst { it.sessionId == sessionId }
        if (i < 0) return null
        val p = pendingSends.removeAt(i)
        publishQueue()
        return p
    }
    /** Drop one chat's parked prompts (Stop). Other chats' queues are untouched -- discarding
     *  them because you hit Stop in a different conversation loses input you never cancelled. */
    private fun clearQueueFor(sessionId: String?) {
        pendingSends.removeAll { it.sessionId == sessionId }
        publishQueue()
    }
    /** Re-key prompts typed before any chat was bound onto the session that just became
     *  ready. They carry `sessionId == null`, which matches no real chat, so every drain
     *  (`dequeueFor(sid)` on Ready, `dequeueFor(owner)` on RunEnded) skips them and they sit
     *  in the chip forever. */
    private fun bindOrphanSends(sessionId: String) {
        if (pendingSends.none { it.sessionId == null }) return
        val orphans = pendingSends.filter { it.sessionId == null }
        pendingSends.removeAll { it.sessionId == null }
        orphans.forEach { pendingSends.add(it.copy(sessionId = sessionId)) }
        publishQueue()
    }
    // True between sendPrompt and RunEnded — or, reconciled, while the server reports a
    // live run id for the on-screen session (an adopted turn: started here before a
    // reconnect, or by another client). `busy` is UI state and is also set while merely
    // queued, so it cannot answer "is the wire busy" -- this can.
    private var turnInFlight = false
    // Which session owns the in-flight turn. A run belongs to ONE session/connection;
    // a global gate here let a different session's send steer into a dead run (no RunEnded
    // on its own connection) and wedge the whole app. Keep the owner so we only steer/block
    // the session that actually holds the turn.
    @Volatile private var turnInFlightSession: String? = null
    // Every chat with a turn on the wire. Turns are concurrent per session (a
    // roam peer and main can stream together), so a background chat's turn must
    // survive a switch and its completion must not clear the chat on screen.
    private val inFlight = mutableSetOf<String>()
    // Observable (a snapshot map) so the chat lists can mark every chat with a turn
    // still running — see [runningElsewhere].
    private val activeRunIds = mutableStateMapOf<String, String>()

    // Side-channel work the core reported running on a hidden session (the dev
    // advisor's review of the turn that just ended, a tool-run label pass). Not a
    // turn: no RunEnded ever fires for it, so it is the ONE thing `inFlight` cannot
    // see — and a phone that released its hold at `onRunEnded` let the review be
    // cancelled by a sleeping socket (gh#121). Map of kind -> count.
    private val hiddenWork = mutableStateMapOf<String, Int>()

    /** True when [sessionId] has a turn running that is not the chat on screen: a turn
     *  this device started and then left, or one it adopted from another device. Read in
     *  composition, so a list row updates when the run starts or ends. */
    fun runningElsewhere(sessionId: String): Boolean =
        sessionId != currentSession.value && activeRunIds.containsKey(sessionId)

    /** When the core last SAID anything about a turn (run id, run end, any item).
     *  Backs the stuck-turn readout: a chat that has been "working" with nothing
     *  arriving for a long time is the state the user reports, and the two causes
     *  look different — a live run id means goose still owns a run (something in
     *  the turn is hung), no run id means goose already closed it and the end
     *  signal never reached us. */
    @Volatile private var lastCoreEventAt = 0L
    private fun noteCoreEvent() { lastCoreEventAt = android.os.SystemClock.elapsedRealtime() }

    /** One line of turn state for a turn that has gone quiet, or "" when it is
     *  ticking along normally (or nothing is running). Shown next to the typing
     *  indicator, so a screenshot of a stuck turn answers "whose fault is it?". */
    fun turnDiag(): String {
        if (!busy.value) return ""
        val sid = currentSession.value ?: return ""
        // Ask the CORE: it holds the turn, the run id goose announced and the idle
        // clock the watchdog acts on. An app-side guess said "quiet 0s" whenever
        // any row twitched, which hid the very state this is for.
        val core = runCatching { core.turnDiag(sid) }.getOrNull().orEmpty()
        if (core.isEmpty()) {
            // Not (or no longer) a core turn: say so rather than nothing.
            return " · no core turn · quiet ${quietSecs()}s · ui rows=${messages.size}"
        }
        return " · $core · ui rows=${messages.size}"
    }

    /** App-side turn events, shown under the core's log: the core says what IT
     *  decided, this says what the UI did with it. A run-end the core emitted but
     *  the app ignored (an id that did not match the chat on screen) is invisible
     *  from either side alone. */
    private val appTurnLog = ArrayDeque<String>()
    internal fun noteApp(line: String) {
        if (appTurnLog.size >= 200) appTurnLog.removeFirst()
        appTurnLog.addLast(line)
        // The dialog is a 200-line ring buffer read off a screenshot; a stuck turn
        // needs the WHOLE sequence, and the failing line is exactly the one that
        // scrolls off. Logcat and an app-private file both survive the dialog.
        runCatching { android.util.Log.i("GrouseTurn", line) }
        runCatching {
            val f = java.io.File(appContext.filesDir, "turn.log")
            if (f.length() > 200_000) {
                val keep = f.readText().takeLast(100_000)
                f.writeText(keep)
            }
            f.appendText(line + "\n")
        }
    }

    /** The last core log line already copied to logcat (see [mirrorCoreLog]). */
    private var coreLogSeen: String? = null
    /** How many untimed core log lines (recorded panics) are already mirrored. */
    private var coreLogOtherSeen = 0
    /** A core log line proper: `  12345ms  text`. Anything else is panic text. */
    private val coreLogTimed = Regex("""^\s*\d+ms\s""")

    /** Copy the core's new turn-log lines to logcat under `GrouseCore`.
     *
     *  The core's log holds the decisions a "why did it reload" report turns on — what an
     *  open planned, what the server's count made of it, a merge gap, a resync — and it
     *  was readable only in the in-app dialog, 80 lines deep. `adb logcat -s GrouseTurn
     *  GrouseCore` now shows both sides in one timeline.
     *
     *  MAIN THREAD ONLY, and never from inside a core callback: `core.turnLog()` takes the
     *  core's state lock. */
    private fun mirrorCoreLog() {
        val all = runCatching { core.turnLog() }.getOrNull().orEmpty()
            .lines().filter { it.isNotBlank() }
        // The core appends its recorded panics AFTER the timed lines, every time.
        // Tracking "the last line seen" over the whole text therefore stopped at a
        // panic line for good, and nothing was mirrored again (found 2026-12-09 on
        // a phone whose core had caught two panics). Timed lines and the rest are
        // tracked apart.
        val timed = all.filter { coreLogTimed.containsMatchIn(it) }
        // The core's buffer is a ring: when the line we stopped at has rotated out,
        // everything it holds is new.
        val from = coreLogSeen?.let { timed.lastIndexOf(it) + 1 } ?: 0
        for (line in timed.drop(from)) runCatching { android.util.Log.i("GrouseCore", line) }
        timed.lastOrNull()?.let { coreLogSeen = it }
        val other = all.filterNot { coreLogTimed.containsMatchIn(it) }
        for (line in other.drop(coreLogOtherSeen)) {
            runCatching { android.util.Log.w("GrouseCore", line.take(600)) }
        }
        coreLogOtherSeen = maxOf(coreLogOtherSeen, other.size)
    }

    /** Absolute path of the app-private turn log (pull with `adb shell run-as`). */
    fun turnLogPath(): String = java.io.File(appContext.filesDir, "turn.log").absolutePath

    /** The core's turn-lifecycle log plus the app's own view of the same events. */
    fun turnLog(): String = buildString {
        append(runCatching { core.turnLog() }.getOrNull().orEmpty())
        append("\n-- app --\n")
        append("currentSession=").append(currentSession.value).append('\n')
        append("roamPeer=").append(currentRoamPeer).append(" turnInFlight=")
        append(turnInFlight).append(" owner=").append(turnInFlightSession).append('\n')
        append("busy=").append(busy.value).append(" rows=").append(messages.size).append('\n')
        for (line in appTurnLog) { append(line).append('\n') }
    }

    private fun quietSecs(): Long =
        if (lastCoreEventAt == 0L) 0L
        else (android.os.SystemClock.elapsedRealtime() - lastCoreEventAt) / 1000

    /** The chat being opened becomes the one whose turn state the UI shows. */
    private fun resetTurnRouting(sessionId: String? = currentSession.value) {
        // Leaving a chat cannot confirm a steer that chat still owns: un-flag it so the card
        // shows as queued again (and drains with the rest of that chat's queue), instead of
        // going back to it later and finding a spinner over a turn that is long gone.
        if (currentSession.value != sessionId) revertSteers(currentSession.value)
        activeRunId = sessionId?.let { activeRunIds[it] }
        activeRunIdState.value = activeRunId
        turnInFlightSession = sessionId?.takeIf { inFlight.contains(it) }
        turnInFlight = turnInFlightSession != null
        busy.value = turnInFlight
        // `compacting` is a transient hint for the chat on screen; per-session tracking
        // survives the switch so run-end can still invalidate the chat that was compacting.
        compacting.value = sessionId?.let { compactingSessions.contains(it) } == true
        compactionStatus.value = ""
        // A different chat's rows are on screen (this list is rebuilt on open), and a
        // stale id could only ever match a row of the chat we just left.
        streamingRowId.value = null
        // The chip and the queue cards describe THIS chat's queue, and the queue is
        // per-chat. Use the session being opened (currentSession is still the old one here).
        publishQueue(sessionId)
        // Reset context routing for the DESTINATION, not whichever chat the core has bound
        // yet. This paints its cache and recomputes its own pending/loading state on a switch.
        val reportSession = contextReportSession.value
        contextReportSession.value = sessionId
        contextReport.value = contextReportForDestination(
            sessionId, reportSession, contextReport.value, reportCache,
        )
        contextReportLoading.value = sessionId?.let { contextReportGate.awaiting(it) } == true
    }

    /** A new main wire cannot deliver the old MAIN turns' RunEnded: drop those,
     *  leaving roam peers' turns alone (they ride their own connections and
     *  still deliver theirs — the old clear wiped them too, gh#111). */
    private fun clearTurnState() {
        val dropped = inFlight.filter { !it.startsWith("roam:") }
        inFlight.removeAll(dropped.toSet())
        val droppedRuns = activeRunIds.keys.filter { !it.startsWith("roam:") }
        droppedRuns.forEach { activeRunIds.remove(it) }
        for (sid in dropped) wake.releaseSession(sid, "clear-turn-state")
        // Re-derive what the on-screen chat still owns: a roam chat keeps its
        // turn across a main-wire reconnect; a dropped main chat goes idle.
        resetTurnRouting(currentSession.value)
        compactionStatus.value = ""
        streamingRowId.value = null
    }


    // --- grouse-core (the wire is the core's; these are the only handles we hold) ----------
    // The core's OWN constructor fires callbacks synchronously (the cache-directory seed
    // emits onSessions before the first connect), so `main` MUST be initialized before
    // `core` — declared here, not with the other handlers below.
    private val main = Handler(Looper.getMainLooper())

    // The foreground service holds the process; this holds the CPU while a turn
    // is live so a screen-off app can still answer keepalives and stream frames.
    // Owners are per session so roam/main turns can overlap without one ending
    // releasing the other's lock. Declared before `core`: its constructors can
    // fire callbacks synchronously and run-end/adoption callbacks touch this.
    private val wake = TurnWakeLock(appContext, main) { noteApp(it) }

    // --- Voice: push-to-talk STT (goose dictation) + on-device TTS ------------
    // The STT half is goose's dictation (the client records, the server transcribes
    // via a configured provider); the TTS half is client-side, fed by the core's
    // on_speak stream (CONTRACT §5). See docs/TRANSCRIPT_MODEL.md.
    // Conversation mode's speaker. onIdle returns the loop to LISTENING when the last
    // chunk finishes playing, so the state line follows the actual audio.
    private val speaker = Speaker(appContext) {
        main.post { if (voiceState.value == VoiceState.SPEAKING) voiceState.value = VoiceState.LISTENING }
    }
    /** True once the current turn's first real reply chunk has been spoken. */
    private var replyStarted = false
    /** Covers the wait before the model's first word: a silent loop reads as dead, and a
     *  car is a bad place to wonder whether it heard you. Cancelled — and cut off — the
     *  instant the reply speaks, so it never delays the real answer. */
    private val thinkingFiller = Runnable {
        if (voiceState.value == VoiceState.IDLE || replyStarted) return@Runnable
        speaker.speak("Let me think for a moment.", voiceGeneration)
    }
    private var voiceLoop: VoiceLoop? = null
    /** Conversation mode: IDLE (off), LISTENING, TRANSCRIBING, SPEAKING. */
    val voiceState = mutableStateOf(VoiceState.IDLE)
    /** Mic level 0..1 while listening — the "it is actually running" indicator. */
    val voiceLevel = mutableStateOf(0f)
    /** A one-line voice message for the composer ("didn't catch that", a failure). */
    val voiceNotice = mutableStateOf<String?>(null)
    /** Epoch for spoken audio and posted speak callbacks. Bumped by Stop, barge-in,
     *  chat switch, lock/background and wire loss so a chunk from a superseded turn
     *  can never be spoken after the user has moved on. */
    private var voiceGeneration = 0L
    /** The one dictation request currently in flight. The core's callback has no
     *  id, so we accept exactly one reply and invalidate it on timeout/cancel. */
    private var voiceRequestId: String? = null
    private var voiceRequestSession: String? = null
    private var voiceTimeout: Runnable? = null
    private var voiceWakeOwner: String? = null
    /** Raw JSON of goose's dictation provider status (backs an eventual STT picker). */
    val dictationProviders = mutableStateOf("")
    // Which build is actually installed is a question the app could not answer: there is
    // no About screen, and CI ships several sideloads a day (2026-11-30, four of them). The
    // turn log is where such questions get asked, so it says so once, at startup.
    init {
        runCatching {
            val info = appContext.packageManager.getPackageInfo(appContext.packageName, 0)
            val code = if (android.os.Build.VERSION.SDK_INT >= 28) info.longVersionCode
            else @Suppress("DEPRECATION") info.versionCode.toLong()
            noteApp("app: grouse ${info.versionName} ($code)")
        }
    }

    // The core owns the socket, reconnect/backoff, the transcript, and the caches. `unstable`
    // is the _goose/unstable/* shim (recipes, schedules, skills, extensions, tools, config).
    private val core: Core = Core(object : CoreListener {
        override fun onStatus(status: ConnectionStatus) { main.post { onCoreStatus(status) } }        override fun onSessions(sessions: List<SessionSummary>) { main.post { onCoreSessions(sessions) } }
        // The rich item stream (docs/TRANSCRIPT_MODEL.md): the only transcript
        // channel. Only Reset carries a session id; every other op is stamped here,
        // on the emitting thread, with the store's owner (from the last Reset) so a
        // queued paint for the chat we just left cannot land after the switch.
        @Volatile private var emittedItemOwner: String? = null
        override fun onItem(op: TranscriptOp) {
            if (op is TranscriptOp.Reset) emittedItemOwner = op.sessionId
            val owner = when (op) {
                is TranscriptOp.Reset -> op.sessionId
                else -> emittedItemOwner ?: runCatching { core.activeSessionId() }.getOrNull()
            }
            main.post { onCoreItem(op, owner) }
        }
        override fun onUsage(used: Long, size: Long, cost: Double, currency: String) {
            main.post { usage.value = AcpEvent.Usage(used.toInt(), size.toInt(), cost, currency) }
        }
        override fun onRunEnded(sessionId: String, stopReason: String) {
            // FFI-boundary probe: logged SYNCHRONOUSLY on the callback thread so a
            // dropped `main.post` (or a lost callback) is distinguishable from a
            // dropped event at the core. `onCoreRunEnded` — NOT `onRunEnded`: the
            // same name as this override made the posted lambda resolve to itself
            // (the shared `onCore*` convention exists for exactly this reason).
            noteApp("ffi: runEnded $sessionId stop=$stopReason")
            main.post { onCoreRunEnded(sessionId, stopReason) }
        }
        // Sanitized, sentence-sized speakable text (docs/TRANSCRIPT_MODEL.md) — one
        // TTS utterance per chunk, played in order as it arrives. Speech belongs to
        // conversation mode: with the mic off a reply is read, not heard.
        override fun onSpeak(text: String) {
            if (voiceState.value == VoiceState.IDLE) return
            // Capture the epoch on the core thread. A Stop/chat switch/lock/wire
            // drop posted before this lambda runs bumps it, and the chunk is then
            // discarded instead of being spoken into the wrong screen.
            val observed = voiceGeneration
            main.post {
                if (!voiceGenerationCurrent(voiceGeneration, observed)) return@post
                if (!voicePermits(unlocked, appForeground, microphoneGranted())) return@post
                if (!replyStarted) {
                    replyStarted = true
                    main.removeCallbacks(thinkingFiller)
                    // Anything playing this early is the thinking filler: cut it so
                    // the real answer starts now instead of queueing behind it.
                    speaker.stop()
                }
                if (voiceState.value != VoiceState.SPEAKING) voiceState.value = VoiceState.SPEAKING
                speaker.speak(text, voiceGeneration)
            }
        }
        override fun onConfig(options: List<CoreConfigOption>) { main.post { onCoreConfig(options) } }
        override fun onPermissionRequest(request: PermissionRequest) { main.post { onCorePermission(request) } }
        override fun onElicitationRequest(request: ElicitationRequest) {
            val label = request.owner.label.ifBlank { request.owner.kind }
            main.post { onElicitation(label, request.requestId, request.schema, request.sessionId, true) }
        }
        override fun onSessionDeleted(sessionId: String) { main.post { onCoreSessionDeleted(sessionId) } }
        override fun onSessionTouched(sessionId: String, title: String, updatedAt: String) {
            main.post { onCoreSessionTouched(sessionId, title, updatedAt) }
        }
        override fun onProjects(projects: List<ProjectSummary>) { main.post { onCoreProjects(projects) } }
        override fun onRoamPeerStatus(label: String, status: String) {
            // `this@ConnectionManager.` is load-bearing: unqualified, the name resolves to
            // THIS override (same signature) and the posted runnable re-enters it — one
            // real core event then self-replicates on the main looper at ~700k/s (the
            // "storm": 744k re-deliveries of a single status, main thread pegged, UI dead).
            main.post { this@ConnectionManager.onRoamPeerStatus(label, status) }
        }
        override fun onRoamSessions(label: String, sessions: List<SessionSummary>) {
            main.post { this@ConnectionManager.onRoamSessions(label, sessions) }
        }
        override fun onPeerNewSession(label: String, sessionId: String) {
            main.post { this@ConnectionManager.onPeerNewSession(label, sessionId) }
        }
        override fun onActiveRun(sessionId: String, runId: String) {
            main.post { onCoreActiveRun(sessionId, runId) }
        }
        override fun onCommands(commands: List<SlashCommand>) {
            main.post { this@ConnectionManager.commands.value = commands }
        }
        override fun onSessionOpenFailed(sessionId: String, message: String) {
            main.post { onCoreSessionOpenFailed(sessionId, message) }
        }
        /** The only positive answer to "did my open work?". No Reset/Window/Ready
         *  inference: a cached paint can arrive for a different chat, and a status
         *  says the wire is up, not that this chat's load succeeded. */
        override fun onSessionOpened(sessionId: String) {
            main.post { onCoreSessionOpened(sessionId) }
        }
        // My Day: assistant-state's own items over a deterministic tool call (no
        // model turn), gated by the Assistant switch like the tab itself.
        override fun onTasks(tasks: String) { main.post { onCoreTasks(tasks) } }
        override fun onSensitivity(data: String) { main.post { sensitivity.value = data } }
        // The merged area timeline. Dropped unless it is the area on screen: the fetch is
        // async and a user can leave the screen while it is in flight.
        override fun onThreadTimeline(label: String, rows: List<TimelineRow>) {
            main.post { if (label == threadTimelineLabel) threadTimeline.value = rows }
        }
        // `openThread`'s answer: the conversation for that label. The CORE does not open
        // it — binding a chat is this class's own path (turn state, tools, title), and a
        // core-side switch arrived as a `Ready` for an id this app never asked for, which
        // the ready handler (rightly) refuses to adopt. So every thread tap ended in the
        // PREVIOUS chat while the panel showed the thread it thought it had opened.
        override fun onThreadReady(label: String, sessionId: String) {
            main.post {
                openSession(sessionId)
                // The + box: the item exists and its chat is open, so its text goes in as
                // the chat's first message (the issue's context tells the model to file it).
                val first = pendingIssuePrompt
                if (first != null && label.startsWith(ISSUE_LABEL_PREFIX) &&
                    currentSession.value == sessionId
                ) {
                    pendingIssuePrompt = null
                    send(first)
                }
            }
        }
        // A full replay's progress: messages ingested, the server's message count,
        // and `done`. The core owns the numbers (it counts distinct message ids);
        // this only paints them.
        override fun onReplayProgress(sessionId: String, loaded: Long, total: Long, done: Boolean) {
            main.post { onCoreReplayProgress(sessionId, loaded.toInt(), total.toInt(), done) }
        }
        // A file the SERVER shared, downloading into this device's cache. The
        // transcript only ever carried the reference (see ItemKind.FILE), so this
        // is the only place the bytes arrive.
        override fun onAdvisorReport(
            sessionId: String,
            notes: List<uniffi.grouse_core.AdvisorNote>,
        ) {
            // The ROWS arrive as transcript items (`ItemKind.ADVISOR`) — the same path a thought
            // or a tool call takes, which is what makes them inline and keeps them in the store
            // for a chat that is not on screen. This callback is the batch, for the log only.
            if (notes.isEmpty()) return
            val marks = notes.joinToString(",") { it.severity }
            noteApp("app: advisor ${notes.size} notes [$marks] for $sessionId")
        }
        // Side-channel work that outlives the visible turn (the dev advisor's review):
        // the core announces it so the process hold and wake lock stay held past
        // `onRunEnded` (gh#121). Runs on main like every other state change.
        override fun onHiddenWork(kind: String, count: Int) {
            main.post { onCoreHiddenWork(kind, count) }
        }
        override fun onFile(event: uniffi.grouse_core.FileEvent) {
            // The core now stamps every file event with the requesting session, so
            // the download card is keyed by owner + path — no path→owner FIFO guess
            // that could cross-wire two peers fetching the same server path. The
            // FIFO stays ONLY as a fallback for older core builds (blank sessionId).
            // `requestId` disambiguates core requests, but the UI row only knows
            // session + path, so that is the key both sides use.
            // Capture HERE — a later switch must not re-key an in-flight download.
            val path = when (event) {
                is uniffi.grouse_core.FileEvent.Progress -> event.path
                is uniffi.grouse_core.FileEvent.Saved -> event.path
                is uniffi.grouse_core.FileEvent.Failed -> event.path
            }
            val eventSession = when (event) {
                is uniffi.grouse_core.FileEvent.Progress -> event.sessionId.orEmpty()
                is uniffi.grouse_core.FileEvent.Saved -> event.sessionId.orEmpty()
                is uniffi.grouse_core.FileEvent.Failed -> event.sessionId.orEmpty()
            }
            val ownerKey = if (eventSession.isNotBlank()) {
                fileKey(fileEventSessionId(eventSession), path)
            } else {
                peekFileOwner(path) ?: runCatching { core.activeSessionId() }
                    .getOrNull()?.let { fileKey(it, path) } ?: fileKey(null, path)
            }
            if (event is uniffi.grouse_core.FileEvent.Saved ||
                event is uniffi.grouse_core.FileEvent.Failed) finishFileOwner(path)
            main.post {
                when (event) {
                    is uniffi.grouse_core.FileEvent.Progress ->
                        fileDownloads[ownerKey] =
                            FileDownload("downloading", event.received.toLong(), event.total.toLong(), "", "")
                    is uniffi.grouse_core.FileEvent.Saved -> {
                        // The core wrote it into app-private storage (the only
                        // place it can write without permissions). Hand it to
                        // the user's Downloads folder so it is visible in Files
                        // and outlives the app; the private copy is then dead
                        // weight and goes.
                        val bytes = event.bytes.toLong()
                        fileDownloads[ownerKey] =
                            FileDownload("saved", bytes, bytes, event.localPath, "")
                        val name = event.name
                        val mime = event.mime
                        val local = event.localPath
                        // An inline image is CONTENT, not a download: it paints from the
                        // core's private copy, which is the only path BitmapFactory can
                        // read (an exported copy is a MediaStore content:// URI). It stays
                        // reachable by a tap through FileProvider, so nothing is lost.
                        if (isInlineImage(mime, name, bytes)) return@post
                        thread {
                            val exported = exportToDownloads(appContext, name, mime, local)
                            if (exported != null) {
                                runCatching { java.io.File(local).delete() }
                                main.post {
                                    fileDownloads[ownerKey] = FileDownload("saved", bytes, bytes, exported, "")
                                }
                            }
                        }
                    }
                    is uniffi.grouse_core.FileEvent.Failed ->
                        fileDownloads[ownerKey] = FileDownload("failed", 0, 0, "", event.message)
                }
            }
        }
    }, appContext.filesDir.absolutePath)
    private val projectToolQueue = java.util.concurrent.ConcurrentLinkedQueue<ProjectToolCall>()
    private val projectToolBusy = java.util.concurrent.atomic.AtomicBoolean(false)
    @Volatile private var projectToolActive: ProjectToolCall? = null

    private val unstable = GrouseUnstable(object : GrouseUnstableListener {
        override fun onExport(data: String) { main.post { exportData.value = data } }
        // The owner + request id travel with the payload: (peer/wire, id, form). Keeping them
        // on the queue row (not a single "current form" slot) is what lets two servers ask
        // at once and lets the answer be routed to the right connection.
        override fun onRecipeParams(owner: uniffi.grouse_core.SessionOwner, requestId: String, parameters: String) {
            val label = owner.label.ifBlank { owner.kind }
            main.post { this@ConnectionManager.onRecipeParams(label, requestId, parameters) }
        }
        override fun onElicitation(
            owner: uniffi.grouse_core.SessionOwner,
            requestId: String,
            schema: String,
            sessionId: String,
        ) {
            val label = owner.label.ifBlank { owner.kind }
            main.post { this@ConnectionManager.onElicitation(label, requestId, schema, sessionId) }
        }
        override fun onCompactionStatus(message: String) {
            val sessionId = core.activeSessionId()
            main.post { this@ConnectionManager.onCompactionStatus(sessionId, message) }
        }
        // Context-window usage over the unstable channel (usage_update): roam only
        // transports these notifications, so this is what keeps the context bar live
        // on a roam peer. The core already gates to the displayed session.
        override fun onUsage(used: Long, size: Long, cost: Double) {
            main.post { usage.value = AcpEvent.Usage(used.toInt(), size.toInt(), cost, "USD") }
        }
        override fun onMessageUsage(outputTokens: ULong, elapsedMs: ULong, timeToFirstTokenMs: ULong, cost: Double) {
            main.post { this@ConnectionManager.onMessageUsage(outputTokens, elapsedMs, timeToFirstTokenMs, cost) }
        }
        override fun onAppResource(key: String, html: String) { main.post { this@ConnectionManager.onAppResource(key, html) } }
        override fun onRecipes(recipes: String) { main.post { this@ConnectionManager.onRecipes(recipes) } }
        override fun onSchedules(schedules: String) { main.post { this@ConnectionManager.onSchedules(schedules) } }
        override fun onProjects(projects: String) { main.post { onUnstableProjects(projects) } }
        override fun onSkills(skills: String) { main.post { this@ConnectionManager.onSkills(skills) } }
        override fun onTools(sessionId: String, tools: String) {
            main.post { this@ConnectionManager.onTools(sessionId, tools) }
        }
        override fun onExtensions(extensions: String) { main.post { this@ConnectionManager.onExtensions(extensions) } }
        override fun onSessionExtensions(sessionId: String, extensions: String) {
            main.post { this@ConnectionManager.onSessionExtensions(sessionId, extensions) }
        }
        override fun onExtensionCatalog(sessionId: String, extensions: String) {
            main.post { this@ConnectionManager.onExtensionCatalog(sessionId, extensions) }
        }
        override fun onConfigValue(key: String, value: String) { main.post { this@ConnectionManager.onConfigValue(key, value) } }
        override fun onSupportedModels(provider: String, models: String) {
            main.post { this@ConnectionManager.onSupportedModels(provider, models) }
        }
        override fun onProviders(providers: String) {
            main.post { this@ConnectionManager.onProviders(providers) }
        }
        override fun onPeerProviders(peer: String, providers: String) {
            main.post { this@ConnectionManager.onPeerProviders(peer, providers) }
        }
        override fun onSessionProbe(sessionId: String, updatedAt: String, messageCount: Long) {
            // The core owns resync now (probe → in-place replay); the app never probes.
        }
        override fun onContextReport(sessionId: String, report: String) {
            val request = contextReportGate.complete(sessionId) ?: return
            val parsed = ContextReport.parse(report)
            main.post { acceptContextReport(request, parsed) }
        }
        // Project editor calls are serialized below and run on hidden auto sessions.
        // No model turn is involved; other direct tool callers do not share this queue.
        override fun onToolResult(text: String, isError: Boolean) {
            finishProjectToolCall(text, isError)
        }
        override fun onDictationConfig(providers: String) {
            main.post { this@ConnectionManager.dictationProviders.value = providers }
        }
        override fun onTranscript(text: String) {
            main.post { this@ConnectionManager.onVoiceTranscript(text) }
        }
        override fun onError(method: String, message: String) { main.post { onUnstableError(method, message) } }
    })

    init {
        unstable.setOwner(core)
    }

    val messages = mutableStateListOf<ChatMessage>()
    val status = mutableStateOf("not connected")
    val online = mutableStateOf(false)   // true between Ready and disconnect — for a UI status pill
    val config = mutableStateOf<List<ConfigOption>>(emptyList())
    val sessions = mutableStateOf<List<SessionInfo>>(emptyList())

    /** Negotiated capabilities, keyed by endpoint rather than by chat. The empty key is
     *  the main wire; Roam endpoints use `roam:<label>`. A snapshot is refreshed after
     *  each handshake/open so a plain ACP endpoint cannot inherit Goose controls from
     *  another endpoint. */
    private val capabilitiesByEndpoint = mutableStateMapOf<String, EndpointCapabilities>()
    val mainCapabilities: EndpointCapabilities?
        get() = capabilitiesByEndpoint[""]

    /** The endpoint whose controls belong on screen. A Roam `session/new` has no session
     *  id yet, so the pending/displayed peer is the only safe answer; null must not silently
     *  select Main. Explicit Main-only callers use [mainCapabilities] or
     *  `gooseSupported(null)` instead. */
    val currentEndpointPeer: String?
        get() {
            val shown = currentSession.value
            if (shown != null) return peerOf(shown)
            return newChatPendingPeer ?: currentRoamPeer
        }

    val currentCapabilities: EndpointCapabilities?
        get() = capabilitiesByEndpoint[currentEndpointKey()]
    val currentGooseSupported: Boolean
        get() = currentCapabilities?.gooseSupport == true

    fun capabilitiesForEndpoint(endpoint: String): EndpointCapabilities? =
        capabilitiesByEndpoint[endpoint]

    fun capabilitiesForSession(sessionId: String?): EndpointCapabilities? =
        capabilitiesByEndpoint[endpointKey(sessionId)]

    /** Goose's `_goose/unstable` surface is optional even on an ACP endpoint. The no-arg
     *  form means the endpoint on screen (including a peer session/new); the explicit-null
     *  form is deliberately Main-only for global catalogs and operator settings. Standard
     *  ACP config/commands/prompts do not use either Goose predicate. */
    fun gooseSupported(): Boolean = currentGooseSupported

    fun gooseSupported(sessionId: String?): Boolean =
        capabilitiesForSession(sessionId)?.gooseSupport == true

    fun hasSessionActions(sessionId: String): Boolean {
        val caps = capabilitiesForSession(sessionId) ?: return false
        return caps.gooseSupport || caps.sessionDelete
    }

    private fun endpointKey(sessionId: String?): String =
        peerOf(sessionId)?.let { "roam:$it" } ?: ""

    private fun currentEndpointKey(): String {
        currentSession.value?.let { return endpointKey(it) }
        return currentEndpointPeer?.let { "roam:$it" } ?: ""
    }

    private fun refreshEndpointCapabilities(sessionId: String?) =
        refreshEndpointCapabilitiesForEndpoint(endpointKey(sessionId))

    private fun refreshEndpointCapabilitiesForEndpoint(endpoint: String) {
        // owner_for() resolves a known peer from this prefix even when the peer has
        // no session bound yet. Empty selects the main wire in Core::capabilities.
        val sessionId = if (endpoint.isEmpty()) "" else "roam:${endpoint.removePrefix("roam:")}:"
        val caps = runCatching { core.capabilities(sessionId) }.getOrNull() ?: return
        capabilitiesByEndpoint[endpoint] = caps
    }

    /** The My Day tab's two lists (CONTRACT §3.3), straight from assistant-state. Both
     *  arrive in ONE `on_tasks` so the tab never paints a half-updated pair. */
    val openTasks = mutableStateOf<List<TaskItem>>(emptyList())

    /**
     * The surfacing-sensitivity readout, as the server's JSON: the current level plus what
     * each level would do on today's board (`state_sensitivity_preview`). Kept raw because
     * it is a SETTING's answer, not transcript state — the strip reads the fields it needs
     * and a new number on the server does not need a client change.
     */
    val sensitivity = mutableStateOf<String?>(null)
    val doneTasks = mutableStateOf<List<TaskItem>>(emptyList())
    /** Handed-over work: running, or waiting for review (assistant-state `task`). */
    val handedTasks = mutableStateOf<List<AgentTask>>(emptyList())
    /** `thread label -> session id`, MIRRORED FROM THE CORE on every My Day refresh.
     *
     *  Not persisted and never written here: the map lives on the server
     *  (assistant-state's `thread_sessions`) because a per-device copy forked the
     *  conversation — measured 2026-11-01, "Thread: Global entry" existed twice, once
     *  from each client. This is only what the chat screen reads to answer "is the
     *  conversation on screen a thread chat?"; `core.openThread(label)` is the way in. */
    val threadSessions = mutableStateOf<Map<String, String>>(emptyMap())
    /** Set when a section failed: "nothing to do" and "could not ask" must not look alike. */
    val tasksError = mutableStateOf<String?>(null)
    /** A refresh is outstanding (spinner on the tab's refresh affordance). A CACHED board
     *  does not clear it: those rows are the last answer, the live one is still coming. */
    val tasksLoading = mutableStateOf(false)
    /** True when [openTasks] came from a complete, live board (not a cache paint, not a
     *  partial/failed envelope). Chat cards use this so an empty list before the first
     *  refresh can never read as "every item is closed". */
    val tasksLoaded = mutableStateOf(false)
    /** One-shot composer text for the NEXT chat to open (My Day's "discuss this item"
     *  hands over `About item <id>: ` so the assistant can look the item up). Consumed
     *  by ChatScreen on entry, never persisted: it is a handoff, not a draft store. */
    val pendingDraft = mutableStateOf<String?>(null)

    /** The active chat's WORK LANES (CONTRACT §3.7): delegate/sub-agent runs and every
     *  tool call still in flight, oldest first. goose keeps sub-agent SESSIONS out of
     *  ACP, so the parent's delegate row is the only record of what a sub-agent did —
     *  the core derives this from the transcript it holds, which is why it works for a
     *  roam chat too. Refreshed when a tool row changes (see onCoreItem) and on a turn's
     *  end; the sheet is a plain view of it. */
    val activity = mutableStateOf<List<ActiveWork>>(emptyList())

    /**
     * An AREA's timeline: its My Day cards, the actions taken on them, and this chat's own
     * messages, already merged and ordered by the CORE (`thread_timeline`). Empty until the
     * area's chat is bound and the first fetch answers.
     *
     * The merge is not done here on purpose — see CONTRACT §3.8: two clients merging would
     * disagree about ties and about rows the server never stamped.
     */
    val threadTimeline = mutableStateOf<List<TimelineRow>>(emptyList())
    /** Which area [threadTimeline] belongs to; a late answer for another area is dropped. */
    private var threadTimelineLabel: String? = null

    /** Re-read [activity]. Cheap (a local snapshot, no network), so callers do not batch. */
    fun refreshActivity() {
        io {
            val lanes = runCatching { core.activity() }.getOrNull() ?: return@io
            main.post { activity.value = lanes }
        }
    }

    /** Goose projects, refreshed alongside the session list. A project is a named source with an
     *  id, not a directory -- so filing a chat no longer decides where its tools run, and the
     *  same project is one entry from every client instead of one per cwd spelling. */
    // Seeded from the persisted sources/list so the drawer shows projects
    // immediately on cold start; the live fetch replaces it when it lands.
    val projects = mutableStateOf<List<ProjectInfo>>(parseProjects(store.projectsCache))
    /** Grouse-owned project instruction content and versions, loaded through the new tools. */
    val projectInstructions = mutableStateMapOf<String, String>()
    val projectInstructionVersions = mutableStateMapOf<String, Long>()
    val projectMemory = mutableStateMapOf<String, String>()
    val projectMemoryVersions = mutableStateMapOf<String, Long>()

    /** The server's cron table, and the recipe library the jobs run from. Both are server state
     *  with no local mirror -- every mutation re-lists rather than patching, because paused and
     *  running move without the client asking. */
    val schedules = mutableStateOf<List<ScheduleInfo>>(emptyList())
    val recipes = mutableStateOf<List<RecipeInfo>>(emptyList())

    /** The recipe a job runs, matched by file path -- schedules/list gives a path and
     *  recipes/list gives a path, and nothing gives an id linking them. Null for a job created
     *  with an inline recipe, which the library never saw. */
    fun recipeFor(job: ScheduleInfo): RecipeInfo? =
        recipes.value.firstOrNull { it.filePath.isNotEmpty() && it.filePath == job.source }

    fun refreshSchedules() {
        if (!gooseSupported(null)) return
        io { unstable.schedulesList(); unstable.recipesList() }
    }

    fun setSchedulePaused(id: String, paused: Boolean) {
        if (!gooseSupported(null)) return
        io { if (paused) unstable.schedulesPause(id) else unstable.schedulesUnpause(id) }
    }

    /** Ask for the donut's breakdown. Fire-and-forget: the answer arrives on
     *  [onContextReport], and a server that does not have the method simply never answers. */
    fun requestContextReport(force: Boolean = false) {
        val id = core.activeSessionId() ?: return
        if (!gooseSupported(id)) return
        // A report belongs to ONE chat. Anything showing for a different one is not "a stale
        // number", it is the wrong chat's number, so drop it before anything else.
        if (contextReportSession.value != id) {
            contextReport.value = null
            contextReportSession.value = id
            contextReportLoading.value = false
        }
        // Paint what we already know first: on a long chat the answer takes seconds, and
        // blanking the panel to re-measure the same thing reads as a failure.
        reportCache[id]?.let { contextReport.value = it }
        if (!force && reportCache.containsKey(id)) {
            updateContextReportLoading(id)
            return
        }
        val request = contextReportGate.begin(id)
        updateContextReportLoading(id)
        // A server older than goose 1.58 never answers at all, so stop claiming to measure.
        // The request stays queued: its eventual reply is still generation-checked.
        main.postDelayed({
            contextReportGate.timeout(request)
            updateContextReportLoading(id)
        }, 8000)
        io {
            runCatching { unstable.contextReport(id) }
            // A quiet/failed RPC has no callback to retire its queue entry.
            if (contextReportGate.abandon(request)) main.post { updateContextReportLoading(id) }
        }
    }

    /** Paint only a reply from the current conversation generation. The second generation
     *  check happens HERE, on the main thread: compaction may have landed after the RPC
     *  callback but before this composition. */
    private fun acceptContextReport(request: ContextReportRequest, parsed: ContextReport?) {
        val id = request.sessionId
        val fresh = contextReportGate.isFresh(request)
        if (fresh && parsed != null) reportCache[id] = parsed
        if (id != currentSession.value) return
        contextReportLoading.value = contextReportGate.awaiting(id)
        if (!fresh || parsed == null) {
            // Never replace a newer report that is already cached with an older reply.
            if (contextReportSession.value == id && reportCache[id] == null)
                contextReport.value = null
            return
        }
        contextReportSession.value = id
        contextReport.value = parsed
    }

    private fun updateContextReportLoading(sessionId: String) {
        if (sessionId == currentSession.value)
            contextReportLoading.value = contextReportGate.awaiting(sessionId)
    }

    /** A compaction rewrote the conversation, so every context reading of it is now wrong.
     *  Invalidate even while a report is loading: the old RPC may finish, but its reply is
     *  stale and a fresh request is already queued behind it on `grouse-intents`. */
    private fun forgetContextReport(sessionId: String?) {
        val id = sessionId ?: return
        // Invalidate unconditionally, but only pay for a new tokenization when this chat's
        // report UI/cache was actually in use or a request was already outstanding.
        val refresh = shouldRefreshContextReport(
            sessionId = id,
            activeSessionId = currentSession.value,
            hasVisibleReport = contextReportSession.value == id && contextReport.value != null,
            hasCache = reportCache.containsKey(id),
            hasPending = contextReportGate.hasPending(id),
        )
        contextReportGate.invalidate(id)
        reportCache.remove(id)
        if (contextReportSession.value == id) contextReport.value = null
        if (refresh) requestContextReport(force = true)
    }

    fun runScheduleNow(id: String) {
        if (!gooseSupported(null)) return
        io { unstable.schedulesRunNow(id) }
    }

    fun deleteSchedule(id: String) {
        if (!gooseSupported(null)) return
        io { unstable.schedulesDelete(id) }
    }

    fun setScheduleCron(id: String, cron: String) {
        if (!gooseSupported(null)) return
        io { unstable.schedulesUpdate(id, cron) }
    }

    fun setRecipeCron(recipeId: String, cron: String?) {
        if (!gooseSupported(null)) return
        io { unstable.recipesSchedule(recipeId, cron) }
    }

    fun deleteRecipe(recipeId: String) {
        if (!gooseSupported(null)) return
        io { unstable.recipesDelete(recipeId) }
    }

    /** Save an edited recipe. The caller hands back a full DTO derived from RecipeInfo.raw. */
    fun saveRecipe(recipeId: String, dto: JsonObject) {
        if (!gooseSupported(null)) return
        io { unstable.recipesSave(recipeId, dto.toString()) }
    }

    /** Replace one top-level string field, dropping it when blank. */
    fun recipeWith(r: RecipeInfo, field: String, value: String): JsonObject =
        JsonObject(r.raw.toMutableMap().apply {
            if (value.isBlank()) remove(field) else put(field, JsonPrimitive(value))
        })

    /** Replace one `settings:` key, creating or pruning the settings block as needed. An empty
     *  settings object is removed rather than left behind: goose treats a present-but-empty
     *  block differently from an absent one in some paths. */
    fun recipeWithSetting(r: RecipeInfo, key: String, value: String): JsonObject {
        val settings = ((r.raw["settings"] as? JsonObject)?.toMutableMap() ?: mutableMapOf())
        if (value.isBlank()) settings.remove(key) else settings[key] = JsonPrimitive(value)
        return JsonObject(r.raw.toMutableMap().apply {
            if (settings.isEmpty()) remove("settings") else put("settings", JsonObject(settings))
        })
    }

    /** Skills: the tool-usage guides goose pulls in with load_skill. Server state, listed on
     *  demand -- they change rarely and there is no notification when they do. */
    val skills = mutableStateOf<List<SkillInfo>>(emptyList())

    fun refreshSkills() {
        if (!gooseSupported(null)) return
        io { unstable.sourcesList("skill") }
    }

    @Volatile private var pendingSkillError: String? = null
    fun saveSkill(s: SkillInfo, content: String, onResult: (String?) -> Unit = {}) {
        if (!gooseSupported(null)) {
            onResult("Skills require Goose on Main")
            return
        }
        if (!core.ready()) {
            pendingSkillError = null
            io {
                unstable.sourcesUpdate("skill", s.path, s.name, s.description, content)
                main.post {
                    val err = pendingSkillError
                    pendingSkillError = null
                    onResult(err ?: "Queued — will save when reconnected")
                }
            }
            return
        }
        pendingSkillError = null
        io {
            unstable.sourcesUpdate("skill", s.path, s.name, s.description, content)
            main.post {
                val err = pendingSkillError
                pendingSkillError = null
                onResult(err)
            }
        }
    }
    private fun drainProjectToolQueue() {
        if (!projectToolBusy.compareAndSet(false, true)) return
        val call = projectToolQueue.poll() ?: run {
            projectToolBusy.set(false)
            return
        }
        projectToolActive = call
        // The unstable shim's methods are synchronous RPCs. Callers include the
        // Compose main thread, so always run the actual call on grouse-intents.
        io {
            // Capabilities can change while a call waits behind another project tool.
            // Re-check the queued row's own session, never the currently displayed chat.
            if (!gooseSupported(call.sessionId)) {
                finishProjectToolCall("project tools require Goose on this endpoint", true)
                return@io
            }
            try {
                val arguments = Json.parseToJsonElement(call.arguments).jsonObject
                val projectId = arguments.getValue("projectId").jsonPrimitive.content
                val expectedVersion = arguments["expectedVersion"]?.jsonPrimitive?.longOrNull?.toULong()
                when (call.tool) {
                    "project_memory_read" -> unstable.projectMemoryRead(
                        call.sessionId,
                        projectId,
                        arguments.getValue("key").jsonPrimitive.content,
                    )
                    "project_memory_update" -> unstable.projectMemoryUpdate(
                        call.sessionId,
                        projectId,
                        arguments.getValue("key").jsonPrimitive.content,
                        arguments.getValue("value").jsonPrimitive.content,
                        expectedVersion,
                    )
                    "project_instructions_read" -> unstable.projectInstructionsRead(
                        call.sessionId,
                        projectId,
                    )
                    "project_instructions_update" -> unstable.projectInstructionsUpdate(
                        call.sessionId,
                        projectId,
                        arguments.getValue("content").jsonPrimitive.content,
                        expectedVersion,
                    )
                    else -> finishProjectToolCall("unsupported project tool: ${call.tool}", true)
                }
            } catch (error: Exception) {
                finishProjectToolCall(error.message ?: "project tool call failed", true)
            }
        }
    }

    private fun finishProjectToolCall(text: String, isError: Boolean) {
        val call = projectToolActive ?: run {
            projectToolBusy.set(false)
            return
        }
        projectToolActive = null
        main.post { call.onResult(text, isError) }
        projectToolBusy.set(false)
        drainProjectToolQueue()
    }

    private fun projectToolCallForSession(
        sessionId: String,
        tool: String,
        arguments: JsonObject,
        onResult: (String, Boolean) -> Unit,
    ) {
        if (!features.value || !grouseToolsEnabled.value || !projectsEnabled.value) {
            onResult("project tools are disabled", true)
            return
        }
        if (!live) {
            onResult("not connected", true)
            return
        }
        if (!gooseSupported(sessionId)) {
            onResult("project tools require Goose on this endpoint", true)
            return
        }
        projectToolQueue.add(
            ProjectToolCall(sessionId, tool, arguments.toString(), onResult)
        )
        drainProjectToolQueue()
    }

    private fun projectToolCallForActiveSession(
        tool: String,
        arguments: JsonObject,
        onResult: (String, Boolean) -> Unit,
    ) {
        val sessionId = core.activeSessionId()
        if (sessionId == null) {
            onResult("open a session before using project tools", true)
            return
        }
        projectToolCallForSession(sessionId, tool, arguments, onResult)
    }

    fun readProjectMemory(projectId: String, key: String, onResult: (String, Boolean) -> Unit) {
        projectToolCallForActiveSession(
            "project_memory_read",
            JsonObject(mapOf("projectId" to JsonPrimitive(projectId), "key" to JsonPrimitive(key))),
            onResult,
        )
    }

    fun updateProjectMemory(
        projectId: String,
        key: String,
        value: String,
        expectedVersion: Long? = null,
        onResult: (String, Boolean) -> Unit,
    ) {
        val arguments = mutableMapOf<String, JsonPrimitive>(
            "projectId" to JsonPrimitive(projectId),
            "key" to JsonPrimitive(key),
            "value" to JsonPrimitive(value),
        )
        expectedVersion?.let { arguments["expectedVersion"] = JsonPrimitive(it) }
        projectToolCallForActiveSession(
            "project_memory_update",
            JsonObject(arguments),
            onResult,
        )
    }

    fun readProjectInstructions(projectId: String, onResult: (String, Boolean) -> Unit) {
        projectToolCallForActiveSession(
            "project_instructions_read",
            JsonObject(mapOf("projectId" to JsonPrimitive(projectId))),
            onResult,
        )
    }

    fun updateProjectInstructions(
        projectId: String,
        content: String,
        expectedVersion: Long? = null,
        onResult: (String, Boolean) -> Unit,
    ) {
        val arguments = mutableMapOf<String, JsonPrimitive>(
            "projectId" to JsonPrimitive(projectId),
            "content" to JsonPrimitive(content),
        )
        expectedVersion?.let { arguments["expectedVersion"] = JsonPrimitive(it) }
        projectToolCallForActiveSession(
            "project_instructions_update",
            JsonObject(arguments),
            onResult,
        )
    }

    fun projectMemoryKey(projectId: String, key: String) = "$projectId/$key"

    fun loadProjectMemoryForEditor(
        projectId: String,
        key: String,
        onResult: (String?) -> Unit,
    ) {
        val mapKey = projectMemoryKey(projectId, key)
        readProjectMemory(projectId, key) { text, isError ->
            if (isError) {
                onResult(text)
                return@readProjectMemory
            }
            val payload = Json.parseToJsonElement(text).jsonObject
            val found = payload["found"]?.jsonPrimitive?.booleanOrNull == true
            if (found) {
                projectMemory[mapKey] = payload["value"]?.jsonPrimitive?.contentOrNull.orEmpty()
                payload["version"]?.jsonPrimitive?.longOrNull?.let { version ->
                    projectMemoryVersions[mapKey] = version
                }
            } else {
                projectMemory.remove(mapKey)
                projectMemoryVersions.remove(mapKey)
            }
            onResult(null)
        }
    }

    fun updateProjectMemoryForEditor(
        projectId: String,
        key: String,
        value: String,
        onResult: (String?) -> Unit,
    ) {
        val mapKey = projectMemoryKey(projectId, key)
        updateProjectMemory(
            projectId,
            key,
            value,
            projectMemoryVersions[mapKey],
        ) { text, isError ->
            if (isError) {
                onResult(text)
                return@updateProjectMemory
            }
            val payload = Json.parseToJsonElement(text).jsonObject
            payload["version"]?.jsonPrimitive?.longOrNull?.let { version ->
                projectMemoryVersions[mapKey] = version
            }
            projectMemory[mapKey] = value
            onResult(null)
        }
    }

    fun loadProjectInstructionsForEditor(projectId: String, onResult: (String?) -> Unit) {
        readProjectInstructions(projectId) { text, isError ->
            if (isError) {
                onResult(text)
                return@readProjectInstructions
            }
            val payload = Json.parseToJsonElement(text).jsonObject
            val found = payload["found"]?.jsonPrimitive?.booleanOrNull == true
            if (found) {
                projectInstructions[projectId] =
                    payload["content"]?.jsonPrimitive?.contentOrNull.orEmpty()
                payload["version"]?.jsonPrimitive?.longOrNull?.let { version ->
                    projectInstructionVersions[projectId] = version
                }
            } else {
                projectInstructions.remove(projectId)
                projectInstructionVersions.remove(projectId)
            }
            onResult(null)
        }
    }

    /** Replace a project's instructions. Legacy mode uses whole-source
     *  sources/update; project-memory mode uses the versioned project tool and
     *  fans the saved text out to associated chats. */
    fun saveProjectInstructions(p: ProjectInfo, content: String, onResult: (String?) -> Unit = {}) {
        if (!projectsEnabled.value && !gooseSupported(null)) {
            onResult("Projects require Goose on Main")
            return
        }
        if (projectsEnabled.value) {
            updateProjectInstructions(
                p.id,
                content,
                projectInstructionVersions[p.id],
            ) { text, isError ->
                if (isError) {
                    onResult(text)
                    return@updateProjectInstructions
                }
                val payload = Json.parseToJsonElement(text).jsonObject
                payload["version"]?.jsonPrimitive?.longOrNull?.let { version ->
                    projectInstructionVersions[p.id] = version
                }
                projectInstructions[p.id] = content
                core.projectSessions(p.id).forEach { sessionId ->
                    core.applyProjectInstructions(sessionId, p.id)
                }
                onResult(null)
            }
            return
        }
        pendingSkillError = null
        io {
            unstable.sourcesUpdate("project", p.path, p.name, p.description, content)
            main.post {
                val err = pendingSkillError
                pendingSkillError = null
                onResult(err)
            }
        }
    }


    fun sessionsByProject(): List<Pair<String, List<SessionInfo>>> {
        val byName = projects.value.associate { it.id to it.name }
        return sessions.value
            .groupBy { it.projectId ?: "" }
            .entries
            .sortedWith(compareBy({ it.key.isEmpty() }, { -(it.value.maxOfOrNull { s -> s.updatedAt } ?: "").hashCode() }))
            .map { (id, list) ->
                val label = if (id.isEmpty()) "Unfiled" else (byName[id] ?: id)
                label to list.sortedByDescending { it.updatedAt }
            }
    }

    fun refreshProjects() {
        if (!gooseSupported(null)) return
        io { unstable.sourcesList("project") }
    }

    /** Start a chat already filed under [projectId].
     *
     *  With project memory enabled the core sends only the `grouse.project` tag and
     *  applies the Grouse-owned instructions separately; legacy clients retain
     *  `_meta.projectId`. The core decides the new session's cwd. */
    fun newChatInProject(projectId: String, cwd: String? = null) {
        newSession(cwd = cwd ?: store.workingDir, kind = SessionKind.CHAT, projectId = projectId)
    }
    /** Error text of the in-flight `sources/create`, captured by onUnstableError.
     *  The uniffi call returns Unit — failures surface only through the listener. */
    @Volatile private var pendingCreateError: String? = null

    fun fileSession(sessionId: String, projectId: String?) {
        if (!gooseSupported(sessionId)) return
        io {
            unstable.sessionProject(sessionId, projectId)
            core.recordProjectAssignment(sessionId, projectId)
            projectId?.takeIf { it.isNotBlank() }?.let { project ->
                core.applyProjectInstructions(sessionId, project)
            }
        }
        sessions.value = sessions.value.map {
            if (it.sessionId == sessionId) it.copy(projectId = projectId) else it
        }
    }
    // recentProjects (a locally-remembered list of typed project names) was REMOVED 2026-08-01.
    // It padded the drawer with names the server had never heard of, so a project deleted
    // months ago still rendered -- "Media" outlived its sessions, its directory and its server
    // entry purely because this list remembered it. cm.projects is now the only source.
    val currentSession = mutableStateOf<String?>(null)   // id of the session on screen (for the Assistant binding)

    /** The title of the chat on screen — what the app bar should say instead of "Grouse".
     *  Null when the session id is unset or not (yet) in the loaded list. */
    val currentChatTitle: String?
        get() = currentSession.value?.let { id -> sessions.value.firstOrNull { it.sessionId == id }?.title }

    val busy = mutableStateOf(false)
    val usage = mutableStateOf<AcpEvent.Usage?>(null)   // context window used/size + cost
    /** The server's own attribution of the NEXT request (`_goose/unstable/context/report`):
     * what fills the window, split by system prompt / extension instructions / hints / tool
     * definitions / turn context / compaction summary / messages. Null until asked, and null
     * forever on a server older than goose 1.58 (the call is quiet there by design). */
    val contextReport = mutableStateOf<ContextReport?>(null)
    /** Which chat [contextReport] belongs to. Rendering MUST check this against the chat on
     *  screen: the report is a single value, so a roam chat that has not answered yet would
     *  otherwise paint the last small chat's numbers under its own donut. */
    val contextReportSession = mutableStateOf<String?>(null)
    /** True while the server is measuring. A long chat takes seconds — the report tokenizes
     *  every message — so the sheet says so instead of looking broken. */
    val contextReportLoading = mutableStateOf(false)
    // The last report per session. The answer costs the server a full tokenize of the
    // conversation, so re-opening the panel shows the previous one instantly; only a
    // deliberate refresh asks again.
    private val reportCache = mutableMapOf<String, ContextReport>()
    private val contextReportGate = ContextReportGate()

    /** Forget the context-window reading when the chat on screen changes.
     *
     *  `usage` is the LAST `usage_update` seen, and goose only sends one during a turn — so
     *  a chat that has not had a turn yet has no reading of its own, and the old value
     *  LEAKED into it. That is what made a freshly opened thread chat (one seeded line, no
     *  turns) show a nearly-full donut: it was the context of the long conversation you
     *  had just left. A donut for a chat whose usage is unknown is worse than no donut. */
    private fun resetContextUsage() {
        usage.value = null
    }
    // True while compaction (manual /compact or server-triggered auto-compact) is running. The
    // protocol only ever sends discrete text status lines, never a numeric percentage, so this
    // drives an INDETERMINATE indicator, not a real progress fraction. `compactionStatus` is the
    // goose line that armed it ("Exceeded auto-compact threshold of 70%...", "goose is
    // compacting the conversation...") so the UI can repeat it verbatim; empty when idle.
    val compacting = mutableStateOf(false)
    val compactionStatus = mutableStateOf("")
    // Per-session tracking survives a chat switch; the single Boolean above is only the
    // displayed chat's rendering of this set.
    private val compactingSessions = CompactionSessionTracker()

    /**
     * The row CURRENTLY receiving text chunks — the only bubble that may render as plain
     * text while it grows (re-parsing Markdown on every token is O(n²)).
     *
     * It is set by `AppendText` and cleared at the turn's end, because "the newest row is
     * an assistant row and a turn is running" is NOT the same thing: after sending, the
     * newest row is still the PREVIOUS turn's reply for as long as it takes the new one to
     * appear, so that rule re-rendered finished Markdown as raw `**stars**` and backticks
     * the moment you hit send (measured 2026-11-08). Only the core's own chunks say which
     * bubble is live.
     */
    /** The chat on screen is a dev session — the mode tag the drawer's `</>` marks. */
    val devChat: Boolean
        get() = currentSession.value?.let { id ->
            sessions.value.firstOrNull { it.sessionId == id }?.isDev == true
        } ?: false

    val streamingRowId = mutableStateOf<Long?>(null)
    val commands = mutableStateOf<List<SlashCommand>>(emptyList())
    // Pending server requests, KEYED BY REQUEST ID. A state map (LinkedHashMap-backed) is
    // both the queue and the Compose-observable surface: insertion order is server order,
    // and an answer removes exactly the row it is answering. Two requests from different
    // wires can therefore coexist without either dropping the other.
    val permissions = mutableStateMapOf<String, PendingPermission>()
    val elicitations = mutableStateMapOf<String, PendingElicitation>()
    // Last background RPC failure (sidebar refresh, config read...). Shown as a toast by the
    // UI and cleared; never a transcript bubble.
    val backgroundNotice = mutableStateOf<String?>(null)
    /** Why the on-screen chat could not be loaded (`on_session_open_failed`,
     *  grouse#19), or null. The core substitutes NOTHING on a failed open, so
     *  without this the user is left looking at an empty chat and no reason —
     *  cleared only by the CORE's `onSessionOpened`, never by a paint or a Ready. */
    val openFailed = mutableStateOf<String?>(null)
    // A session/export result waiting for the UI to hand to the Android share sheet.
    val exportData = mutableStateOf<String?>(null)
    // Handed in by OS entry points (share sheet, shortcut, tile), consumed by the UI.
    val pendingShareText = mutableStateOf<String?>(null)
    val pendingShareImages = mutableStateListOf<ImageBlock>()
    val pendingNewChat = mutableStateOf(false)
    // A notification tap that should open a specific session (finished-turn alert). Consumed in MainActivity.
    val pendingOpenSession = mutableStateOf<String?>(null)
    /** A chat the reader was SENT to (a notification tap): it opens at its newest message,
     *  not at the place they last read to, because the newest message is why they are
     *  here. Named by session id; the chat screen consumes it. */
    val openAtNewest = mutableStateOf<String?>(null)
    /** A task push was tapped: land on My Day and re-read it. Consumed in MainActivity. */
    val pendingOpenMyDay = mutableStateOf(false)
    // Draft attachments live here (process-scoped) so a rotation/recreation doesn't drop picked
    // images -- and base64 payloads stay out of the saved-state Bundle (TransactionTooLarge).
    val draftAttachments = mutableStateListOf<ImageBlock>()
    val draftFiles = mutableStateListOf<FileBlock>()
    /** Bumped by `newSession()` and nothing else: "the box must be empty from here". The chat
     *  screen needs a signal because starting a chat WHILE on the chat screen pops the `chat`
     *  route and pushes it again, and Compose reuses the composition slot across that — so the
     *  `rememberSaveable` draft holder survived and the "new" chat opened with the previous
     *  chat's half-typed message (and its attachments) already in the composer. */
    val freshChatSeq = mutableStateOf(0)
    val dynamicColor = mutableStateOf(store.dynamicColor)
    val showAllProviders = mutableStateOf(store.showAllProviders)
    // Live model list for the CURRENT provider, from the server, in memory only -- never
    // persisted.
    val knownModels = mutableStateOf(emptySet<String>())
    // Guards supportedModels() to fire once per provider per connection, not on every Config
    // event (which fires on every option change, not just provider switches).
    private var liveModelsFetchedFor: String? = null
    val extensions = mutableStateOf<List<ExtInfo>>(emptyList())
    val extensionsBusy = mutableStateOf(false)
    // Names of the CURRENT session's enabled extensions -- drives the in-chat "N tools" indicator
    // and its management sheet. Refreshed on every session open (Ready); optimistically updated by
    // toggleSessionExtension since add/remove replies are empty (no server re-list to react to).
    val sessionExtensionNames = mutableStateOf<List<String>>(emptyList())
    // Full extension objects for the CURRENT session (same reply as the names above).
    val sessionExtensionInfos = mutableStateOf<List<ExtInfo>>(emptyList())
    // The extension CATALOG of the server that owns the CURRENT chat (`config/extensions/list`
    // asked on the chat's own connection). Session-scoped because a roam chat's catalog lives
    // on its peer: the sheet needs the rows the chat does NOT have, or an extension missing
    // from a stale session lease can never be seen, let alone added.
    val sessionCatalog = mutableStateOf<List<ExtInfo>>(emptyList())
    // The chat `sessionCatalog` belongs to. Rows are rendered only when it matches the chat on
    // screen: a peer open path has no single "clear" moment, and a stale catalog would offer
    // one server's extensions as addable on the other's chat (with the wrong DTO shape).
    private val sessionCatalogFor = mutableStateOf<String?>(null)

    /** The catalog rows for the chat on screen; empty when the last reply was another chat's. */
    fun catalogFor(session: String?): List<ExtInfo> =
        if (session != null && sessionCatalogFor.value == session) sessionCatalog.value else emptyList()
    // Peer extensions toggled OFF this session, kept so their row (and DTO) survives to be
    // toggled back on. Cleared on session open; local sessions never need it because their
    // rows come from the local global catalog.
    val detachedPeerExts = mutableStateOf<List<ExtInfo>>(emptyList())
    // Tools ACTIVE in the current session, grouped extension -> tool names (the `ext__tool` prefix
    // goose uses, stripped). Reflects available_tools filtering, so it is the "checked" set.
    val sessionTools = mutableStateOf<Map<String, List<String>>>(emptyMap())
    // Full tool catalogue per extension, i.e. what you'd get with no allowlist. Not obtainable
    // directly -- goose has no per-extension tools endpoint -- so it is discovered on demand by
    // discoverTools() and cached here; the cache is persisted (toolCatalogCache) so a cold start
    // does not re-arrow every row as if nothing were ever peeked. Absent = not discovered yet.
    val toolCatalog = mutableStateOf(parseToolCatalogCache(store.toolCatalogCache))
    // Extension whose full catalogue is being discovered; its tools/list reply is the catalogue,
    // not the live set, so the Tools handler must not treat it as sessionTools.
    private var discovering: ExtInfo? = null
    // The catalogue stashed from a peek's tools reply, committed only once the
    // session-extensions re-list (always sent after the peek's add, second) proves
    // the transient attach took — a failed-to-start extension lists nothing, exactly
    // like a genuinely tool-less one. Was it attached before the peek?
    private var pendingCatalog: Pair<ExtInfo, List<String>>? = null
    private var discoveringWasAttached = false

    /** toolCatalog key. The tool-name prefix goose uses IS the extension key
     *  (`extensionmanager__list_resources`), and a peer's extension can share a name with
     *  a local one while exposing a different tool set, so peer-sourced entries are
     *  namespaced by the owning peer. */
    fun catKey(e: ExtInfo): String =
        if (e.fromPeer) "peer:${currentEndpointPeer}:${e.configKey}" else e.configKey

    /** Discovered full tool set for this extension, or null if not discovered yet. */
    fun catalogOf(e: ExtInfo): List<String>? = toolCatalog.value[catKey(e)]

    /** True when a session-scoped tool operation with this ExtInfo would be unsound: the
     *  endpoint on screen lives on a peer but the DTO is local (or vice versa). Callers must
     *  no-op rather than push it. During a peer session/new there is no session id yet, but
     *  currentEndpointPeer still prevents a Main DTO from being used there. */
    private fun wrongNode(e: ExtInfo): Boolean =
        (currentEndpointPeer != null) != e.fromPeer

    private fun wrongNodeForSession(e: ExtInfo, sessionId: String): Boolean =
        (peerOf(sessionId) != null) != e.fromPeer
    // Per-message generation stats (tok/s, cost) for the most recently finished assistant reply.
    // Cleared when a new turn starts so stale numbers don't linger under the next streaming bubble.
    val lastMessageUsage = mutableStateOf<AcpEvent.MessageUsage?>(null)

    /** Fetch the extension list (agent-global). Reply lands as onExtensions.
     *  goose ≥1.42 dropped goosed's REST /config/extensions; this uses the ACP method instead. */
    fun loadExtensions() {
        if (!live || !gooseSupported(null)) { extensions.value = emptyList(); extensionsBusy.value = false; return }
        extensionsBusy.value = true
        io { unstable.listGlobalExtensions() }
    }

    /** Group `ext__tool` names into ext -> [tool]. ONLY mcp-type extensions namespace their tools
     *  this way: developer's are bare (`shell`, `edit`, `tree`), summon's is `delegate`, skills' is
     *  `load_skill`. So an extension with no matching prefix is not "zero tools", it is "cannot be
     *  attributed" -- see toolsAttributable(). Grouping bare names under a bucket and showing that
     *  as a count is what made every builtin read 0. */
    private fun group(names: List<String>): Map<String, List<String>> =
        names.filter { it.contains("__") }
            .groupBy({ it.substringBefore("__") }, { it.substringAfter("__") })

    /** Whether the expander arrow shows. About SUB-TOOLS, not attachment, and answered
     *  WITHOUT a peek whenever the list is already known — cached (this run or a past
     *  process) or DERIVED: an attached row with no session-scoped available_tools runs
     *  unfiltered, so its active namespaced tools ARE the whole list (chatrecall's 1
     *  tool, fetch's 1 tool: never arrowed, no peek paid). Unknown rows get the arrow as
     *  a peek affordance (discoverTools attaches for one round-trip, detaches after);
     *  a zero-active mcp stays unknown — an MCP that has not finished starting also
     *  lists nothing, and hiding its arrow would be a lie about a real list. */
    fun toolsAttributable(e: ExtInfo): Boolean {
        catalogOf(e)?.let { return it.size >= 2 }
        if (e.configKey !in sessionExtensionNames.value) return true
        val restricted = (sessionExtensionInfos.value.firstOrNull { it.configKey == e.configKey }
            ?.raw?.get("available_tools") as? JsonArray)?.isNotEmpty() == true
        if (restricted) return true
        val active = sessionTools.value[e.configKey].orEmpty()
        if (active.isEmpty() && e.type == "mcp") return true
        return active.size >= 2
    }

    /** Whether the full tool CATALOGUE is observable right now. Chat discovery is tied to
     *  the displayed session, never to an unrelated active Main session. Settings has a
     *  separate Main-scope predicate because its rows edit global defaults. */
    val canDiscoverTools: Boolean
        get() = live && currentSession.value != null && gooseSupported()

    val canDiscoverMainTools: Boolean
        get() = live && currentEndpointPeer == null && mainCapabilities?.gooseSupport == true &&
            core.activeSessionId()?.let { peerOf(it) == null } == true

    /** Ask the server for this session's active tools; lands as onTools. Session-bound
     *  unstable calls route to the owning peer (the core resolves `roam:<label>:` ids per connection),
     *  so this serves both main- and peer-owned sessions. */
    fun refreshTools() {
        currentSession.value?.let(::refreshToolsForSession)
    }

    private fun refreshToolsForSession(sid: String) {
        discovering = null
        pendingCatalog = null
        if (!gooseSupported(sid)) return
        io { unstable.listTools(sid) }
    }

    /** Everything the in-chat tool sheet displays, refreshed together on open. */
    fun refreshSessionSheet() {
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        refreshToolsForSession(sid)
        sessionExtensionsListForSession(sid)
        extensionCatalogForSession(sid)
    }

    /** Ask the chat's OWN server for its extension catalog. `listGlobalExtensions` asks the
     *  main connection (the settings screen's defaults), which a peer chat does not live on —
     *  that is what left the sheet listing only what the chat already had. */
    private fun extensionCatalog() {
        currentSession.value?.let(::extensionCatalogForSession)
    }

    private fun extensionCatalogForSession(sid: String) {
        if (!gooseSupported(sid)) return
        io { unstable.extensionCatalog(sid) }
    }

    private fun onExtensionCatalog(sessionId: String, json: String) {
        // Stale replies from a chat the user already left must not become this sheet's rows.
        if (sessionId != currentSession.value) return
        // Parsed as the CONFIG shape (configKey), then flagged with the owning node: a peer
        // row must only ever round-trip a peer DTO (Dtos.ExtInfo.fromPeer).
        val fromPeer = peerOf(sessionId) != null
        sessionCatalog.value = parseGlobalExtensions(json).map { it.copy(fromPeer = fromPeer) }
        sessionCatalogFor.value = sessionId
    }

    private fun sessionExtensionsList() {
        currentSession.value?.let(::sessionExtensionsListForSession)
    }

    private fun sessionExtensionsListForSession(sid: String) {
        if (!gooseSupported(sid)) return
        io { unstable.sessionExtensionsList(sid) }
    }

    /** Discover an extension's FULL tool set. goose only reports ALLOWED tools, so the only way to
     *  see what an allowlist is hiding is to briefly run the extension unfiltered: add it
     *  session-scoped with an empty available_tools, list, then put the real setting back. Entirely
     *  session-local -- config.yaml is untouched -- and self-healing, since the restore re-applies
     *  whatever the session should have. Works on DETACHED rows too: the peek attaches for one
     *  round-trip and detaches again (commit logic in onSessionExtensions), which is what lets
     *  you read a tool list without paying its context cost. */
    fun discoverTools(ext: ExtInfo) {
        val sid = currentSession.value ?: return
        discoverToolsForSession(ext, sid)
    }

    /** Settings edits Main's global defaults. It may only peek through a Main session;
     *  a displayed peer chat must never become a substitute for that endpoint. */
    fun discoverDefaultTools(ext: ExtInfo) {
        if (!canDiscoverMainTools) return
        val sid = core.activeSessionId() ?: return
        if (peerOf(sid) != null) return
        discoverToolsForSession(ext, sid)
    }

    private fun discoverToolsForSession(ext: ExtInfo, sid: String) {
        if (!gooseSupported(sid)) return
        // Catalogue is cached for the process lifetime, but sessionTools is NOT reliably fresh:
        // MCP extensions attach asynchronously after Ready, and the two listTools polls (0s/2.5s)
        // can both miss a slow one. Expanding a cached row used to early-return without any
        // refresh, so the sheet rendered the PREVIOUS session's tool state after a global-default
        // change -- "the session tools list isn't accurate". Refresh cheaply instead.
        if (toolCatalog.value.containsKey(catKey(ext))) { refreshToolsForSession(sid); return }
        if (wrongNodeForSession(ext, sid)) { refreshToolsForSession(sid); return }
        val unfiltered = JsonObject(ext.raw.toMutableMap().apply {
            put("available_tools", JsonArray(emptyList()))
        })
        // A remove of a never-attached extension is a server-side "not found"
        // error, so only pre-remove rows that are actually in the session.
        // Captured locally: the io{} lambda runs on a worker thread later.
        val wasAttached = currentSession.value == sid && ext.configKey in sessionExtensionNames.value
        discoveringWasAttached = wasAttached
        discovering = ext
        io {
            if (!gooseSupported(sid)) return@io
            if (wasAttached) unstable.sessionExtensionsRemove(sid, ext.configKey)
            unstable.sessionExtensionsAdd(sid, toExtensionDto(unfiltered).toString())
        }
        // the add re-lists tools + session extensions (core side) -- see onTools
    }

    /** Restrict `ext` to `allowed` for THIS session only (no config.yaml write). Empty = all. */
    fun setSessionTools(ext: ExtInfo, allowed: Set<String>) {
        if (wrongNode(ext)) return
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        val full = catalogOf(ext).orEmpty()
        // An allowlist equal to the whole catalogue is the same as no allowlist, and storing []
        // keeps it that way if the extension later gains tools.
        val list = if (allowed.size >= full.size && full.isNotEmpty()) emptyList() else allowed.toList()
        val scoped = JsonObject(ext.raw.toMutableMap().apply {
            put("available_tools", JsonArray(list.map { JsonPrimitive(it) }))
        })
        discovering = null
        if (ext.configKey !in sessionExtensionNames.value) {
            // Ticking tools on a DETACHED row attaches the extension restricted
            // to exactly those tools -- enable one, not all.
            if (list.isEmpty()) return
            io { unstable.sessionExtensionsAdd(sid, toExtensionDto(scoped).toString()) }
            sessionExtensionNames.value = sessionExtensionNames.value + ext.configKey
            return
        }
        io {
            unstable.sessionExtensionsRemove(sid, ext.configKey)
            unstable.sessionExtensionsAdd(sid, toExtensionDto(scoped).toString())
        }
    }

    /** Save `allowed` as the GLOBAL default for `ext` (config.yaml; applies to new chats). */
    fun setDefaultTools(ext: ExtInfo, allowed: Set<String>) {
        if (!gooseSupported(null)) return
        val full = catalogOf(ext).orEmpty()
        val list = if (allowed.size >= full.size && full.isNotEmpty()) emptyList() else allowed.toList()
        val updated = JsonObject(ext.raw.toMutableMap().apply {
            put("available_tools", JsonArray(list.map { JsonPrimitive(it) }))
        })
        extensionsBusy.value = true
        io { unstable.addExtension(toExtensionDto(updated).toString(), ext.enabled) }
    }

    /** Enable/disable an extension globally (affects new chats); the reply refreshes the list. */
    fun toggleExtension(e: ExtInfo, enabled: Boolean) {
        if (!gooseSupported(null)) return
        extensionsBusy.value = true
        // The core's set-enabled takes the config KEY (wire param `configKey` since the
        // goose rename; the display name is rejected).
        io { unstable.setExtensionEnabled(e.configKey, enabled) }
    }

    /** Enable/disable one extension for just THIS session (session-scoped API — never touches
     *  config.yaml or any other open session). Optimistic: add/remove replies are empty, so
     *  sessionExtensionNames is updated immediately rather than waiting on a re-list. */
    fun toggleSessionExtension(e: ExtInfo, enabled: Boolean) {
        if (wrongNode(e)) return
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        if (enabled) {
            io { unstable.sessionExtensionsAdd(sid, toExtensionDto(e.raw).toString()) }
            sessionExtensionNames.value = sessionExtensionNames.value + e.configKey
            detachedPeerExts.value = detachedPeerExts.value.filterNot { it.configKey == e.configKey }
        } else {
            io { unstable.sessionExtensionsRemove(sid, e.configKey) }
            sessionExtensionNames.value = sessionExtensionNames.value - e.configKey
            // Keep the peer DTO so the row survives to be re-enabled; the peer's global
            // catalog can't be listed, so a dropped row would be gone until reopen.
            if (e.fromPeer) detachedPeerExts.value = detachedPeerExts.value + e
        }
    }

    /** goose's own provider inventory (`_goose/unstable/providers/list`): which providers
     *  exist, which are usable, and the models each one has. The server is the authority on
     *  all three — the app used to carry a hardcoded catalog AND a hardcoded set of
     *  "configured" providers, and both drifted from whatever the goose actually had. */
    val providers = mutableStateOf<List<ProviderInfo>>(emptyList())

    /** The provider list a picker should show: everything the server knows when the user
     *  asked for the full catalog, otherwise the providers the user actually set up
     *  (`configured` AND `hasCredentials` — `configured` alone includes local endpoints and
     *  detected CLIs that need nothing set). The current selection is always included, so
     *  an off-catalog value stays visible in its own picker instead of silently
     *  vanishing. */
    fun providerChoices(current: String): List<String> =
        providerChoices(providers.value, showAllProviders.value, current)

    /** Provider choices for the chat model sheet. A peer uses its own inventory; Main's
     *  global inventory remains available to Settings and Recipes through [providerChoices]. */
    fun currentProviderChoices(current: String): List<String> {
        val peer = currentEndpointPeer
        val inventory = if (peer != null) peerProviders[peer].orEmpty() else providers.value
        return providerChoices(inventory, showAllProviders.value, current)
    }

    /** Models the server reports for a given provider — the right list for a row whose
     *  provider is not the chat provider (Vision, typically). Empty when unknown, which
     *  leaves the field as free text rather than offering another provider's models. */
    fun modelsFor(provider: String): List<String> =
        providers.value.firstOrNull { it.id == provider }?.models.orEmpty()

    /** Re-ask Main's provider inventory, asking goose to refresh each provider's saved
     *  model list from its live API first (grouse#93). This is deliberately not routed
     *  through the displayed peer. */
    fun refreshProviders() {
        if (!gooseSupported(null)) return
        io { unstable.providersRefresh() }
    }

    /** Re-ask for the active provider's live model list without blanking what is on
     *  screen (the reply replaces it in `onSupportedModels`). supportedModels is a
     *  Main-scoped API; a peer-owned chat must not trigger it with the peer's provider id. */
    fun refreshModels() {
        val provider = config.value.firstOrNull { it.id == "provider" }?.currentValue.orEmpty()
        if (provider.isBlank() || currentEndpointPeer != null || !gooseSupported(null)) return
        liveModelsFetchedFor = provider
        io { unstable.supportedModels(provider) }
    }

    /** Opening the model sheet: refresh this provider's live models AND the provider
     *  inventory. A peer gets its own inventory through the peer-addressed core API;
     *  Main's global providers/supportedModels calls are never used as a fallback. */
    fun refreshModelSheet() {
        if (!gooseSupported()) return
        val peer = currentEndpointPeer
        if (peer != null) {
            refreshProvidersForEndpoint(peer)
            return
        }
        refreshMainModelSheet()
    }

    /** Main-only model refresh for global Settings/advisor screens. */
    fun refreshMainModelSheet() {
        if (!gooseSupported(null)) return
        refreshModels()
        refreshProviders()
    }

    /** Recipes are Main-global too, even when a peer chat remains on screen. The recipe
     *  picker needs the Main provider inventory, not the peer's config provider id. */
    fun refreshRecipeModelSheet() {
        if (!gooseSupported(null)) return
        refreshProviders()
    }

    private fun onProviders(json: String) {
        providers.value = nextProviders(providers.value, json)
    }

    fun setDynamicColor(v: Boolean) { store.dynamicColor = v; dynamicColor.value = v }
    fun setShowAllProviders(v: Boolean) { store.showAllProviders = v; showAllProviders.value = v }

    /** Toggle the model-written run labels (issue #13): store it and push it to the core. */
    fun setRunSummaries(v: Boolean) { store.runSummaries = v; core.setRunSummaries(v) }

    /** Review every dev-session turn on a hidden session (Settings → Dev). Global by
     *  design, and off until asked for: each review costs one inference. */
    fun setAdvisor(v: Boolean) { store.advisor = v; core.setAdvisor(v) }

    /** One advisor note: what to say, and how hard it presses (`blocker`/`concern`/`nit`,
     *  docs/ADVISOR.md). */
    data class AdvisorNote(val severity: String, val text: String)




    /** Outbound image rescale (CONTRACT §8.1). Core policy, app toggle. */
    fun setRescaleImages(v: Boolean) { store.rescaleImages = v; core.setImageRescale(v) }

    /** Debug diagnostics: the core/app turn log and the live turn-state readout. Purely
     *  client-side (the core always keeps the log), so this only flips the UI gate. */
    fun setDebugTools(v: Boolean) { store.debugTools = v }

    // The unstable shim's intents are SYNCHRONOUS RPCs (round-trip the server on the
    // calling thread) — unlike the core's own async intents. Calling them on the main
    // thread freezes the UI for the whole call (the drawer's refreshSidebar used to do
    // exactly that: opening the menu hung until session/list + sources/list returned, so
    // tapping Settings "did nothing"). Every blocking intent goes through this thread.
    private val intents = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
        Thread(r, "grouse-intents").apply { isDaemon = true }
    }
    private fun io(block: () -> Unit) { intents.execute(block) }

    // MCP-App template cache: "$extension|$uri" -> HTML. Templates are static per server
    // version and shared across tools/messages/sessions, so one fetch serves everything —
    // including transcript replays, which re-emit every historical tool_call. Snapshot state
    // (not a plain map) so a pinned pane recomposes when its template finally lands. Seeded
    // from disk and written back on fetch: a pin persisted from a previous run then paints on
    // a cold start instead of racing session activation (or wedging on a fetch that never
    // routes). A cold-start pin has no transcript row to update and would otherwise sit on
    // "Loading…".
    private val appHtmlCache = mutableStateMapOf<String, String>().apply { putAll(store.appTemplates) }
    private val appFetchInFlight = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    /** Per-session pinned MCP-App (one appKey per session). Seeded from disk; the UI observes
     *  the CURRENT session's entry and the template is (re)fetched into appHtmlCache on demand. */
    val pinnedApps = mutableStateMapOf<String, String>().apply { putAll(store.pinnedApps) }

    private fun persistPins() { store.pinnedApps = pinnedApps.filterValues { it.isNotEmpty() } }

    /** Pin `appKey` to the current session, replacing any previous pin. Pinning is per session:
     *  the docked app belongs to the chat it was pinned in. */
    fun pinApp(appKey: String) {
        val session = currentSession.value ?: return
        if (appKey.isEmpty() || !gooseSupported(session)) return
        pinnedApps[session] = appKey
        persistPins()
        ensurePinnedAppLoaded(appKey)
    }

    fun unpinApp() {
        val session = currentSession.value ?: return
        pinnedApps.remove(session)
        persistPins()
    }

    /** (Re)fetch the current session's pinned template. The appKey IS "<extension>|<uri>", so
     *  this needs no transcript row; a cached copy paints immediately and this refreshes it in
     *  the background. Peer-owned chats stay on the cached/plain-row path until the template
     *  cache can be namespaced by endpoint. */
    fun ensurePinnedLoaded() { ensurePinnedAppLoaded(pinnedApps[currentSession.value].orEmpty()) }

    private fun ensurePinnedAppLoaded(appKey: String) {
        if (appKey.isEmpty()) return
        val session = currentSession.value ?: return
        if (!gooseSupported(session)) return
        // The persisted template cache is endpoint-global; do not reuse a Main
        // template for a peer (or vice versa) while that cache shape remains.
        if (peerOf(session) != null) return
        // The read must route on the session the pin belongs to AND the core must have made
        // that session active: during a switch activeSessionId() still names the previous
        // session, and resources/read against a session it cannot route returns WITHOUT a
        // callback (unstable.rs `route` else-return) — leaving the in-flight marker set and
        // wedging the pin on "Loading template…" forever. onCoreReady retries once settled.
        // A cached template still refreshes here (in the background): the persisted copy paints
        // immediately, so a failed refresh can never blank the pane.
        if (core.activeSessionId() != session) return
        val sep = appKey.indexOf('|')
        if (sep <= 0) return
        if (!appFetchInFlight.add(appKey)) return
        // appKey is "<extension>|<uri>" but resourcesRead takes (session, uri, extension).
        io {
            if (!gooseSupported(session) || core.activeSessionId() != session) {
                appFetchInFlight.remove(appKey)
                return@io
            }
            unstable.resourcesRead(session, appKey.substring(sep + 1), appKey.substring(0, sep))
        }
    }

    /** The transcript message backing a pinned appKey (its tool input + fetched template),
     *  or a synthetic message from the cache when the transcript no longer holds the call. */
    fun pinnedMessage(appKey: String): ChatMessage? =
        messages.lastOrNull { it.role == "mcpapp" && it.appKey == appKey && it.appHtml.isNotEmpty() }
            ?: messages.lastOrNull { it.role == "mcpapp" && it.appKey == appKey }
            ?: appHtmlCache[appKey]?.let { ChatMessage("mcpapp", "", appKey = appKey, appHtml = it) }

    private var live = false
    private var connecting = false
    private var lastSessionId: String? = null
    // The "Loading…" bar and its counts: armed by the core's replay progress (it
    // reports progress only when nothing is on screen), by an explicit reload and by a
    // resync; closed by the core's typed open answer (or replay-progress done / open
    // failure) — NEVER inferred from a Reset, a Window or a status change. A TAP does
    // not arm it: see [openPending].
    val replayActive = mutableStateOf(false)
    val replayDoneTick = mutableStateOf(0)
    // Replayed source messages counted so far — feeds the "Loading… N" title while a big
    // history streams in. Without it a long replay sat on a static "Connecting…" and looked
    // hung; the count proves it is advancing.
    val replayProgress = mutableStateOf(0)
    /** The session's message count as the SERVER reports it (`onReplayProgress`),
     *  0 while unknown. The reload bar's denominator: "412 / 4215" instead of a
     *  bare count that cannot say how much is left. */
    val replayTotal = mutableStateOf(0)

    /** A tapped chat has neither painted nor answered yet. It hides the "empty chat"
     *  landing copy (the chat is not empty, it has not arrived) WITHOUT a spinner: the
     *  core paints a cached chat within milliseconds, and a spinner on every tap was a
     *  flash. Ended by the first paint with rows, the open answer, an open failure or a
     *  lost wire. */
    val openPending = mutableStateOf(false)
    /** [openPending] outlived [OPEN_SPINNER_DELAY_MS]: nothing cached was painted, so
     *  the chat shows its loading spinner. */
    val openSlow = mutableStateOf(false)
    private val openSlowRunnable = Runnable { if (openPending.value) openSlow.value = true }

    private fun beginOpenWait() {
        main.removeCallbacks(openSlowRunnable)
        openPending.value = true
        openSlow.value = false
        main.postDelayed(openSlowRunnable, OPEN_SPINNER_DELAY_MS)
    }

    private fun endOpenWait() {
        main.removeCallbacks(openSlowRunnable)
        openPending.value = false
        openSlow.value = false
    }

    /** True while the chat's pinned-app dock is open. The shell suspends the main drawer's
     *  swipe gesture on it: scrolling the dock's nested WebView leaks its horizontal component
     *  to the drawer, which otherwise flings the left menu open over the dock. */
    val pinnedDockOpen = mutableStateOf(false)

    /** Config option ids this client exposes — shared with Screens.kt so the same single
     *  list drives both the Settings picker and the saved-option restore. */
    private val optionIds = CONFIG_IDS

    /** The ServerConfig the app last handed the core (mirrors the core's own last_config, so
     *  this process knows whether a fresh `connect()` is needed before new/open intents). */
    private var lastConfig: ServerConfig? = null
    /** Set when the first `connect()` of the process (or a config change) created a transient
     *  session; the Ready handler then opens the real target. */
    private var pendingResumeAfterConnect: String? = null
    private var pendingNewSessionAfterConnect: Boolean = false
    /** The shown session a mismatched Ready already tried to re-open. One attempt per
     *  tap: a genuinely unloadable session must surface its failure, not loop. */
    private var reopenAttemptedFor: String? = null
    /** Saved provider/model/mode picks re-applied once per connection (the core does not
     *  re-apply them; the old client's applyDesired did). */
    private var desiredApplied = false

    val configured: Boolean get() = store.hasKey()

    /** Connect using the already-saved host/port/key (post-unlock auto-connect, and the
     *  explicit "connect" on the connection screens).
     *
     *  Resumes the chat on screen when THIS wire owns it. This used to pass `resume = null`,
     *  which is not a reconnect at all: the core binds a fresh `session/new` and the user's
     *  tap landed them on a blank chat next to the one they were reading. It no longer names
     *  a chat when a PEER owns the screen either — that would bind a main chat and paint it
     *  over the peer's transcript (see `resumeTarget`); it attaches instead. */
    fun connectSaved() {
        if (!permitted(AgentIntent.CONNECT)) return
        if (!store.hasKey()) return
        endRetry(MAIN_RETRY_KEY)   // an explicit connect gets the whole schedule back
        linkFailed.value = false
        reconnectMain()
    }

    // --- Roam (parallel iroh peers) -------------------------------------------
    // The CORE owns the peer registry (CONTRACT §6): `roam_connect(card, label)` dials a peer
    // in browse mode (sessions arrive as onRoamSessions), `roam_open_session(label, id)` makes
    // it the chat owner, `roam_disconnect(label)` closes it. The app only mirrors which peer
    // owns the chat (for the UI) and stores the pasted cards (the dialing identity is the
    // core's own, generated + persisted by the core).
    data class RoamPeer(val name: String, val card: String, val fingerprint: String)

    val roamPeers = mutableStateListOf<RoamPeer>()
    /** Live connection status per peer label: "connecting" | "ready" | "disconnected" | "error: …".
     *  The core keeps ALL dialed peers connected simultaneously, so each is tracked here. */
    val roamStatus = mutableStateMapOf<String, String>()
    /** The core's iroh dial + ACP handshake have their own timeouts now, but keep a belt-and-
     *  suspenders watchdog so a peer stuck in ANY connecting phase flips to an explicit error
     *  instead of hanging forever. Cancelled on any terminal event AND the moment the core
     *  starts its supervised reconnect ("connecting: reconnect N") — from there the core's
     *  supervisor owns the retry window (minutes, with its own terminal error), and the
     *  watchdog must not false-error a peer that is legitimately re-dialing. The per-phase
     *  status the core emits ("connecting: dialing/handshake/listing sessions") stays visible
     *  until the flip, so the user can see exactly where it stalled. */
    private val roamDialTimeoutMs = 25_000L
    private val roamWatchdogs = HashMap<String, Runnable>()
    /** Peers the user explicitly disconnected — never re-dialed behind their back. */
    private val explicitRoamOff = java.util.Collections.synchronizedSet(mutableSetOf<String>())
    private fun cancelRoamWatchdog(name: String) {
        roamWatchdogs.remove(name)?.let { main.removeCallbacks(it) }
    }
    private fun armRoamWatchdog(name: String) {
        cancelRoamWatchdog(name)
        val r = Runnable {
            // Flipped to a hard error only if the peer is STILL in a connecting phase —
            // but NOT the core's supervised reconnect ("connecting: reconnect N"): once
            // the supervisor starts retrying, it owns the window (minutes, its own
            // terminal error) and a false "no reply" here would mask real recovery.
            val st = roamStatus[name]
            if (st?.startsWith("connecting") == true && !st.startsWith("connecting: reconnect")) {
                roamStatus[name] = "error: no reply from host — check the host accepted this device and its relay is reachable"
                if (currentRoamPeer == name) {
                    status.value = "roam: $name — no reply from host — check acceptance and relay reachability"
                }
            }
        }
        roamWatchdogs[name] = r
        main.postDelayed(r, roamDialTimeoutMs)
    }
    /** Name of the peer that owns the current chat, or null (main connection). */
    @Volatile var currentRoamPeer: String? = null
        private set

    fun loadRoamPeers() {
        roamPeers.clear()
        store.roamPeers.forEach { (n, c) ->
            roamPeers.add(RoamPeer(n, c, runCatching { cardFingerprint(c) }.getOrDefault("")))
        }
        // Auto-connect a saved peer only if this process has NEVER tried it. An
        // error is a message to read, not a cue to re-dial: this screen used to
        // replace it with "connecting" before it could be read, which is why a
        // failed endpoint looked like an endless retry. Recovery is explicit (the
        // card's Retry) or the foreground return's one fresh attempt.
        roamPeers.forEach { peer ->
            if (peer.name !in explicitRoamOff && roamStatus[peer.name] == null &&
                permitted(AgentIntent.ROAM_CONNECT)) {
                connectRoam(peer.name)
            }
        }
    }

    /** The device's iroh secret key, created once and held in SecureStore.
     *  DISPLAY ONLY: the core generates + persists its OWN roam identity on first use (its
     *  data dir is not reachable from the app), so the key a host sees in `peers list` at dial
     *  time is the core's, not this one. Kept so the pairing screen has a key to show. */
    fun roamIdentity(): String = store.roamIdentity
        ?: identityGenerate().also { store.roamIdentity = it }

    /** Hex public key — what a host sees in `peers list` before accepting. */
    val roamPublicKey: String
        get() = runCatching { identityPublicKey(roamIdentity()) }.getOrDefault("")

    /** This device's shareable connection card (`goose+roam://` + base64url JSON), built from
     *  this device's identity so a HOST can reach it. The same payload the QR encodes: version 1,
     *  endpoint = this public key, no relay URLs (LAN-direct; the card decoder accepts empty relays).
     *  A host that receives this card can `roam peers accept` this device and dial it back. */
    val deviceCard: String
        get() {
            val key = roamPublicKey
            if (key.isBlank()) return ""
            val json = "{\"version\":1,\"endpoint_id\":\"$key\",\"relay_urls\":[]}"
            val b64 = android.util.Base64.encodeToString(json.toByteArray(Charsets.UTF_8),
                android.util.Base64.URL_SAFE or android.util.Base64.NO_WRAP or android.util.Base64.NO_PADDING)
            return "goose+roam://$b64"
        }

    /** Add a peer from its card; returns null on success, else the error text. */
    fun addRoamPeer(name: String, card: String): String? {
        val fp = try { cardFingerprint(card) } catch (t: Throwable) { return t.message ?: "invalid card" }
        store.roamPeers = store.roamPeers + (name to card)
        roamPeers.add(RoamPeer(name, card, fp))
        return null
    }

    fun removeRoamPeer(name: String) {
        store.roamPeers = store.roamPeers - name
        roamPeers.removeAll { it.name == name }
        roamStatus.remove(name)
        cancelRoamWatchdog(name)
        // Always close the core-side peer, not only when it owns the chat: an error/watched
        // peer that no longer matches currentRoamPeer would otherwise keep dialing forever.
        disconnectRoam(name)
    }

    /** Disconnect the named peer. Simultaneous-connection aware: the chat is cleared ONLY if the
     *  named peer is the one owning the current session — disconnecting a non-owning peer must not
     *  tear down a chat live on another endpoint.
     *
     *  This is a user action, so the peer is marked explicitly-off: the core's supervisor stops
     *  re-dialing and the app's foreground re-poke must not silently undo the choice. */
    fun disconnectRoam(name: String) {
        val peer = name
        explicitRoamOff.add(peer)
        cancelRoamWatchdog(peer)
        if (currentRoamPeer == peer) currentRoamPeer = null
        if (newChatPendingPeer == peer) newChatPendingPeer = null
        core.roamDisconnect(peer)
        sessions.value = sessions.value.filterNot { peerOf(it.sessionId) == peer }
        if (peerOf(currentSession.value) == peer) {
            discardRepaint(); endOpenWait()
            messages.clear(); currentSession.value = null
        }
        roamStatus[peer] = "disconnected"
    }

    /** Start a fresh chat on a roam peer: session/new on the peer's connection
     *  (the core resolves the cwd and reports ready once created). The new
     *  session arrives via on_peer_new_session, which opens the chat.
     *
     *  `mode` is `dev` for a dev session, null for a plain chat: the tag is written by
     *  THAT peer's goose and cannot be changed afterwards, so it is chosen here. */
    fun newRoamSession(name: String, mode: String? = null) {
        if (!permitted(AgentIntent.ROAM_SESSION)) return
        beginNewRoamChat(name)
        if (mode == null || mode.isBlank()) {
            core.roamNewSession(name)
        } else {
            // Blank cwd: the core uses a working dir known on this peer only.
            core.roamNewSessionWithMode(name, "", mode)
        }
    }

    /** Start a fresh chat on a roam peer in a caller-chosen working dir. goose
     *  natively honors the cwd on session/new (a `serve --roam` host defaults
     *  to $HOME otherwise); blank uses only a cwd known on this peer. */
    fun newRoamSessionIn(name: String, cwd: String) {
        if (!permitted(AgentIntent.ROAM_SESSION)) return
        beginNewRoamChat(name)
        core.roamNewSessionIn(name, cwd)
    }

    /** Leave the chat currently on screen BEFORE the peer answers `session/new`.
     *
     *  The main-wire `newSession()` does this synchronously (`open(resume = null)`), so a
     *  new chat never inherits the old one's turn state. The roam path used to only fire
     *  `roamNewSession*` and wait for `on_peer_new_session`: until the peer's round trip
     *  landed, the previous chat stayed on screen with ITS `busy`/turn state — a busy chat
     *  read "Queue message…" with a Stop button, and a send parked behind a turn that the
     *  old chat no longer owned (gh#164). Reset the screen and turn routing here so the
     *  composer starts idle on a blank chat; the new session id arrives via
     *  `on_peer_new_session` → `openSession("roam:<label>:<id>")`.
     *
     *  `currentSession` goes null while waiting (a new chat has no id yet) — the same shape
     *  `newSession()` uses for the main wire. */
    /** The peer whose `session/new` is in flight for a new roam chat, or null. Set by
     *  [beginNewRoamChat]; cleared by its answer (`on_peer_new_session`) or by the
     *  peer's `alert:` on a failed create (gh#164). */
    @Volatile private var newChatPendingPeer: String? = null

    private fun beginNewRoamChat(peer: String) {
        noteApp("app: newRoamSession $peer (was ${currentSession.value})")
        newChatPendingPeer = peer
        pendingOpenAssistant = false
        pendingAssistantRename = false
        launchQuiet = false
        freshChatSeq.value += 1
        shelveShownChat(null)
        discardRepaint(); endOpenWait()
        messages.clear(); lastSessionId = null; currentSession.value = null; clearSessionConfigState()
        voiceChatChanged()
        resetContextUsage()
        currentRoamPeer = peer
        openFailed.value = null
        // Empty composer AND the turn routing for "no session on screen": no stale
        // busy/activeRunId from the chat we just left.
        resetTurnRouting(null)
        clearSessionConfigState()
        publishQueue(null)
        // There is no session id until the peer answers session/new. Refresh this
        // peer's snapshot now; currentCapabilities must not fall back to Main while
        // the new-chat screen is open.
        refreshEndpointCapabilitiesForEndpoint("roam:$peer")
    }

    /** The configured global working dir (prefills a roam cwd prompt). */
    fun workingDir(): String = store.workingDir

    /** Make the core's roam dial present THE identity the host accepted.
     *
     *  The core keeps its own `roam_identity` file ({cacheDir}/roam_identity) and generates a
     *  NEW secret there on first use if absent — a different key from the one this app shows on
     *  the pairing screen (roamPublicKey / the QR / deviceCard, all derived from SecureStore).
     *  A host that accepted the app's key then receives a dial under an UNACCEPTED key and the
     *  handshake hangs at "connecting" with no error. Seeding that file with the app's own
     *  secret (when they differ, and only when the app has one) makes the dial identity equal
     *  the accepted one. cacheDir here is appContext.filesDir — passed into Core at construction,
     *  which is exactly where CacheStore.dir() resolves, so this path is guaranteed aligned. */
    private fun seedRoamIdentity() {
        val secret = roamIdentity()
        if (secret.isBlank()) return
        val target = java.io.File(appContext.filesDir, "roam_identity")
        runCatching {
            if (target.readText().trim() != secret) target.writeText(secret)
        }.onFailure { /* best-effort: a dial under the core's own generated key still works if the */
            /* user accepts THAT key instead; the mismatch is only the root cause we prevent here. */ }
    }

    /** Dial a peer in browse mode. Its sessions arrive via on_roam_sessions and the user
     *  picks one; openSession is what binds the chat to a peer, never this.
     *
     *  This used to bind the chat too -- set currentRoamPeer, clear `messages` and null
     *  currentSession. Auto-connect calls it once PER SAVED PEER, so with two endpoints the
     *  open chat was wiped twice and currentRoamPeer was left pointing at whichever peer
     *  sorted last even though no peer owned the chat. A non-null currentRoamPeer then gates
     *  out the MAIN connection's entire ready path (onCoreReady), so the main session never
     *  got repointed, tools never listed, sessions never re-listed. Dialing is not owning. */
    fun connectRoam(name: String) {
        if (!permitted(AgentIntent.ROAM_CONNECT)) return
        val peer = roamPeers.firstOrNull { it.name == name } ?: return
        // A manual connect IS the user reconnecting: lift the explicit-off mark
        // so future drops get supervised re-dials again.
        explicitRoamOff.remove(name)
        roamStatus[name] = "connecting"
        armRoamWatchdog(name)
        // The core generates + persists the device identity itself; browse-mode dial. Seed it
        // with OUR accepted secret first (see seedRoamIdentity) so the dial key matches.
        seedRoamIdentity()
        core.roamConnect(peer.card, name)
    }

    // THE MODEL (parity with the main connection): the CORE's supervisor re-dials
    // a dropped peer while the process lives (backoff + resume, CONTRACT §6), so
    // the app never nudges a mid-retry peer — that nudge was the old wedged loop.
    // The app only acts where the core cannot: after a process death/refreeze the
    // budget may be spent, so the foreground return (setForeground) and the
    // START_STICKY service restart re-poke dead wires, and a peer the user
    // explicitly disconnected (explicitRoamOff) is left alone.

    // connectHome() re-enters composition every time the lock screen (or any recreation) swaps
    // AppRoot back in; only the FIRST call per process connects. Later calls are no-ops.
    private var homeOpened = false

    /** A launch OPENS NOTHING. It brings the wire up and leaves the app on its landing page
     *  until the reader picks a chat — no Assistant landing, no resumed conversation pulled
     *  onto the screen, nothing opened a minute later by a `session/list` that arrived while
     *  they were somewhere else.
     *
     *  It also BINDS nothing (`attachOnly`): a resume target would be bound on the server, and
     *  binding is the same act as DISPLAYING it (core `hub.display` + `replace_rich`), so the
     *  launch would paint the last MAIN chat into a client that is about to show a landing
     *  page — and, before `launchQuiet` existed, adopt it. An attached wire serves
     *  `session/list`, projects and My Day with no session at all; the first tap opens.
     *
     *  Returns true only for the first call of this process (the launch), so the shell can put
     *  the landing page up without fighting a later re-entry from the lock screen. While locked
     *  it returns false WITHOUT consuming that first call: the UI re-issues it on unlock. */
    fun connectHome(): Boolean {
        if (!permitted(AgentIntent.CONNECT)) return false
        if (!store.hasKey()) return false
        if (homeOpened) return false
        homeOpened = true
        // A launch that already names its chat (a notification tap, a shortcut) on the
        // main wire is not a landing-page launch. Attaching first made that chat wait for
        // the attach to finish and then open as a second step; left alone, the open that
        // follows resumes it in the connect itself, and the core paints its saved rows
        // before the socket exists. A peer's chat still wants the main wire attached.
        val named = pendingOpenSession.value
        if (named != null && peerOf(named) == null) {
            noteApp("app: launch names $named; resuming it instead of attaching")
            return false
        }
        launchQuiet = true
        open(attachOnly = true)
        return true
    }

    /** Set by a launch connect: any session that turns up unasked must not be adopted as the
     *  chat on screen. An attached launch produces none; this is the belt for a resume that
     *  arrives from elsewhere. Consumed once. */
    @Volatile private var launchQuiet = false

    /** Save new credentials and connect fresh (from the Connect screen). */
    fun connect(host: String, port: String, key: String, workingDir: String) {
        if (!permitted(AgentIntent.CONNECT)) return
        val (h, p) = normalizeHostPort(host, port)
        store.host = h; store.port = p; store.secretKey = key
        store.workingDir = workingDir
        lastSessionId = null; clearSessionConfigState()
        endRetry(MAIN_RETRY_KEY)
        linkFailed.value = false
        open(resume = null)
    }

    /** Accept a host pasted in any shape and return a bare (host, port), because the socket URL is
     *  built as `wss://host:port/acp` with plain interpolation — a leftover `https://` or trailing
     *  `/acp` produces `wss://https://…` and silently never connects (this bit a real setup).
     *  Strips any scheme and path; if the host carried its own `:port` that wins over the field. */
    private fun normalizeHostPort(rawHost: String, rawPort: String): Pair<String, String> {
        var h = rawHost.trim()
            .replace(Regex("^[A-Za-z][A-Za-z0-9+.-]*://"), "")   // strip scheme (http/https/ws/wss)
            .substringBefore('/')                                 // drop any path
            .trim()
        var p = rawPort.trim()
        val colon = h.lastIndexOf(':')                            // host:port -> split (IPv4/host only)
        if (colon > 0) {
            val tail = h.substring(colon + 1)
            if (tail.isNotEmpty() && tail.all { it.isDigit() }) { p = tail; h = h.substring(0, colon) }
        }
        return h to p
    }

    /** Refresh sessions AND the projects that label them. Kept as one call so the two can never
     *  drift -- a session list newer than the project list renders groups labelled by raw id.
     *  `allSessions` is the unified core view, so a peer's chat is in the drawer without
     *  the client maintaining a second roam store; `listSessions` asks the main wire to
     *  refresh its side first and the onSessions event republishes the answer. */
    fun refreshSidebar() {
        // Load the project catalog first: it enables fresh grouse.project
        // membership claims for the session list that follows.
        if (mainCapabilities?.gooseSupport == true) io { unstable.sourcesList("project") }
        core.listSessions()
        coreAllSessions()?.let(::publishSessions)
        // Presence for chats that are not on screen (grouse#62, tier 2): a chat running
        // on another device gets its marker from `on_active_run`, which the lists already
        // draw — the core caps the batch, throttles per chat and routes per peer.
        probeActiveRuns(sessions.value.map { it.sessionId })
    }

    /** Ask the core whether the chats the drawer shows have a run in flight elsewhere
     *  (grouse#62). Only ADDS markers; a chat not probed is never shown as idle. */
    private fun probeActiveRuns(ids: List<String>) {
        if (ids.isEmpty()) return
        runCatching { core.probeActiveRuns(ids.take(12)) }
    }

    /** Archive a session: history stays on disk, it just leaves the list. The soft option --
     *  deleteSession is the permanent one. */
    fun archiveSession(sessionId: String) {
        core.archiveSession(sessionId)
        sessions.value = sessions.value.filterNot { it.sessionId == sessionId }   // optimistic
        if (sessionId == store.assistantSessionId) store.assistantSessionId = null
    }

    /** Restore an archived session: the core re-lists and the drawer repopulates,
     *  so there is no optimistic removal to undo here. */
    fun unarchiveSession(sessionId: String) { core.unarchiveSession(sessionId) }

    /** Serialize a session server-side; the reply lands in [exportData] and the UI opens the
     *  Android share sheet with it. */
    fun exportSession(sessionId: String) {
        if (!gooseSupported(sessionId)) return
        io { unstable.exportSession(sessionId) }
    }

    /** A chat's artifacts shelf (gh#123): files and images carried by its transcript. */
    fun artifacts(sessionId: String): List<Artifact> =
        runCatching { core.artifacts(sessionId) }.getOrDefault(emptyList())

    /** Publish this device's UnifiedPush endpoint into the server's config (GROUSE_PUSH_ENDPOINT),
     *  so the server's senders always POST to the current token. Best-effort. */
    fun publishPushEndpoint(url: String) {
        // Endpoint publication is operator config on Main, never a peer chat's config.
        if (url.isBlank() || mainCapabilities?.gooseSupport != true) return
        io { unstable.configUpsert("GROUSE_PUSH_ENDPOINT", url) }
    }

    /** Answer a pending elicitation form and drop exactly that row from the queue.
     *  The DTO overload keeps the existing sheet call site; the id overload is the one that
     *  talks to the core, so a stale sheet cannot answer a newer request. */
    fun answerElicitation(e: AcpEvent.Elicitation, values: Map<String, JsonPrimitive>?, cancelled: Boolean = false) =
        answerElicitation(e.requestKey, e.recipeParams, values, cancelled, e.portable)

    fun answerElicitation(
        requestId: String,
        recipeParams: Boolean,
        values: Map<String, JsonPrimitive>?,
        cancelled: Boolean = false,
        portable: Boolean = false,
    ) {
        if (!permitted(AgentIntent.ANSWER_ELICITATION)) return
        if (requestId.isBlank()) return
        io {
            if (recipeParams) {
                // Recipe-params answers ride the same UI but a different wire shape:
                // {action:"submit"|"cancel", values:{key:string}} — values must be STRINGS
                // (RecipeParamsResponse is HashMap<String,String> server-side).
                // The LEADING request id is the routing key on the core's new API: without
                // it, a form from a roam peer could be answered on the main wire.
                if (cancelled || values == null) unstable.respondRecipeParams(requestId, "cancel", "{}")
                else unstable.respondRecipeParams(
                    requestId,
                    "submit",
                    buildJsonObject { values.forEach { (k, v) -> put(k, v.content) } }.toString())
            } else {
                val respond = { action: String, content: String ->
                    if (portable) core.respondElicitation(requestId, action, content)
                    else unstable.respondElicitation(requestId, action, content)
                }
                when {
                    cancelled -> respond("cancel", "")
                    values == null -> respond("decline", "")
                    else -> respond(
                        "accept",
                        buildJsonObject { values.forEach { (k, v) -> put(k, v) } }.toString())
                }
            }
        }
        elicitations.takeRequest(requestId)
    }

    /** Delete a session outright (history gone server-side). Archive remains the soft option. */
    fun deleteSession(sessionId: String) {
        // The core emits onSessionDeleted only after the server accepts the
        // deletion. A rejected or unsupported delete leaves this row intact.
        core.deleteSession(sessionId)
    }

    private fun onCoreSessionDeleted(sessionId: String) {
        sessions.value = sessions.value.filterNot { it.sessionId == sessionId }
        if (sessionId == store.assistantSessionId) store.assistantSessionId = null
        if (currentSession.value != sessionId) return
        freshChatSeq.value += 1
        shelveShownChat(null)
        discardRepaint(); endOpenWait()
        messages.clear(); lastSessionId = null; currentSession.value = null
        clearSessionConfigState()
        voiceChatChanged()
        resetContextUsage()
        resetTurnRouting(null)
        publishQueue(null)
    }

    /** Move a chat into a project (or back to /state): the sanctioned working_dir rewrite.
     *  Also the in-app repair for sessions stranded by a renamed project directory. */
    fun moveSession(sessionId: String, cwd: String) {
        io { unstable.workingDirUpdate(sessionId, cwd) }
        sessions.value = sessions.value.map {          // optimistic
            if (it.sessionId == sessionId) it.copy(cwd = cwd) else it
        }
        store.rememberSessionCwds(listOf(sessionId to cwd))
    }

    /** Set a session's title (the reply re-lists). */
    fun renameSession(sessionId: String, title: String) {
        val t = title.trim()
        if (t.isEmpty()) return
        core.renameSession(sessionId, t)
        sessions.value = sessions.value.map {          // optimistic
            if (it.sessionId == sessionId) it.copy(title = t) else it
        }
    }

    fun openSession(sessionId: String, knownKind: SessionKind? = null) {
        if (!permitted(AgentIntent.OPEN_SESSION)) return
        // Do not leave the previous chat's provider/model picker visible while
        // this destination loads (or when its config response is empty).
        if (currentSession.value != sessionId || currentEndpointPeer != peerOf(sessionId)) {
            clearSessionConfigState()
        }
        // An explicit open supersedes any Roam session/new still in flight. Otherwise
        // a later Main new-chat with currentSession=null could inherit the old peer.
        newChatPendingPeer = null
        // The tap chooses the endpoint whose controls the drawer/chat should use.
        // This is a synchronous snapshot read; the open itself remains asynchronous.
        refreshEndpointCapabilities(sessionId)
        noteApp("app: openSession $sessionId (was ${currentSession.value})")
        // Opening a chat is a user action, so it re-arms the retry schedule even out of a
        // red dot: the tap IS the "try again".
        linkFailed.value = false
        // Cancel any deferred "open the assistant thread" -- the user has since picked a specific
        // session and that choice wins.
        pendingOpenAssistant = false
        pendingAssistantRename = false
        launchQuiet = false          // an explicit pick ends the launch's "adopt nothing"
        // Switching chats re-points the turn state at the chat being opened; a
        // turn still running in the chat you left is neither steered nor cleared.
        resetTurnRouting(sessionId)
        // The chat being left is cleared, not kept on screen: a list still showing it would
        // take a tap, a scroll position or a send meant for that one. A chat seen recently
        // is put back from memory in this same message (see [shelf]); any other paints
        // within milliseconds from the core's cache.
        //
        // The chat ALREADY on screen is the exception, and keeps its rows: the core sends
        // an open as the difference from what this client shows, which for a chat it is
        // still showing is nothing at all. Clearing here left the right title over an
        // empty chat until the app was restarted (see `opensChatOnScreen`).
        if (opensChatOnScreen(currentSession.value, sessionId)) {
            flushRepaint()   // rows of a repaint still being collected are this chat's too
            lastSessionId = sessionId
        } else {
            shelveShownChat(sessionId)
            discardRepaint()
            messages.clear(); lastSessionId = sessionId; currentSession.value = sessionId
            unshelve(sessionId)
        }

        voiceChatChanged()
        resetContextUsage()
        // A new tap supersedes any earlier failure notice.
        openFailed.value = null
        // Clearing the dot: opening the session consumes its staged content.
        sessions.value = sessions.value.map { if (it.sessionId == sessionId) it.copy(hasNew = false) else it }
        // Roam: the session lives on the peer -- the core routes the chat to it.
        val peer = peerOf(sessionId)
        if (peer != null) {
            // A main open deferred while the first connect was in flight must never be
            // consumed later over a peer screen: binding a main session DISPLAYS it.
            pendingResumeAfterConnect = null
            currentRoamPeer = peer
            // Saved peers are dialed when the drawer's Roam tab is first shown. A chat
            // opened before that (a notification tapped from a cold start) names a peer
            // the core has never heard of, and the open was dropped without a word: a
            // blank chat and a spinner that never ended. Dial the saved peers first.
            if (roamStatus[peer] == null) loadRoamPeers()
            // Same rule as a main open: the core paints the peer's cached snapshot at
            // once, and reports replay progress itself when there is none to paint.
            replayActive.value = false
            replayProgress.value = 0
            if (roamPeers.none { it.name == peer }) {
                // Not a peer this device has saved: nothing can ever answer the open. The
                // screen is not a peer's either, or the main wire's Ready would skip it.
                currentRoamPeer = null
                endOpenWait()
                openFailed.value = "This chat is on \"$peer\", which is not one of this device's Roam connections."
                noteApp("app: openSession $sessionId names unknown peer $peer")
                return
            }
            beginOpenWait()
            core.roamOpenSession(peer, sessionId)
            return
        }
        currentRoamPeer = null
        open(resume = sessionId, kind = knownKind)
    }

    /** Force the on-screen chat to be re-fetched from the server, replacing a
     *  local view that drifted (a turn that dropped mid-stream left it partial).
     *
     *  QUICK (grouse#18): the core decides by freshness — a current cache
     *  suppresses the replay, a stale one merges a bounded tail, an incomplete
     *  store still replays in full — and either way the replay is ingested
     *  silently and painted once, so the chat lands on its newest messages.
     *
     *  The pull-up handle's first stop (see [reloadPullAction]); also the
     *  automatic path on every open and on a reconnect's resume. Safe as the
     *  default because the core checks the server's message count before it
     *  suppresses a replay, so a chat another client moved on is fetched. */
    fun refreshCurrent() = reloadCurrent(full = false)

    /** Replay the open chat from its first prompt, ignoring cache freshness
     *  (grouse#18's FULL reload): the escape hatch when the local view is known
     *  to have drifted, behind a deliberate hold gesture. */
    fun reloadCurrentFromStart() = reloadCurrent(full = true)

    /** A hard refresh is the user asking for the HISTORY, not a screenful. The
     *  core paints the newest window and pages the rest through `loadOlder`, so
     *  drain the pages instead of leaving a 60-row chat — which reads as "the
     *  refresh lost everything". */
    private var drainingHistory = false
    /** Guards `replayActive` against a reload the core never answers (see reloadCurrent). */
    private var reloadSeq = 0

    private fun reloadCurrent(full: Boolean) {
        if (!permitted(AgentIntent.RELOAD)) return
        val sid = currentSession.value ?: return
        if (capabilitiesForSession(sid)?.loadSession != true) return
        // ONE reload at a time is the CORE's rule: `refresh_session(Full)` returns
        // without clearing anything while `replaying` holds this session, so a
        // repeated hold costs one dropped intent, not a torn transcript. This used
        // to be a client-side `return` as well — and `replayActive` is left true by
        // a roam open that never reported back (its `"ready"` never came, or the
        // peer dropped), so that guard could do exactly one thing: swallow the
        // user's own reload with NO bar, NO toast, and no way to tell it from a
        // reload that fetched nothing (reported 2026-11-12: "full refresh doesn't
        // seem to be actually grabbing the latest messages"). The 8s timer below
        // is only a STUCK-UI guard: it releases the handle and says the core has
        // not answered yet. It never decides whether the open succeeded.
        replayActive.value = true
        replayProgress.value = 0
        replayTotal.value = 0
        openFailed.value = null
        // The core owns owner routing: `refreshSession` detects the `roam:` prefix,
        // rebinds the peer as display owner and asks that peer to re-load (honoring
        // FULL), or falls through to the main wire. The client must not pick a wire
        // here -- a peer refresh and a main refresh are the same intent.
        drainingHistory = full
        core.refreshSession(sid, if (full) RefreshMode.FULL else RefreshMode.QUICK)
        // Every reload says what it is doing: a changes-only reload of a current chat
        // fetches nothing and repaints nothing, which must not look like a dead gesture.
        backgroundNotice.value = if (full) "Replaying this chat from the start…" else "Checking for new messages…"
        // The bar is armed optimistically, so SOMETHING has to disarm it if the core
        // never reports. Two silent paths exist: the core refuses a forced reload while
        // it believes one is already in flight, and a roam peer that is not connected
        // drops the command outright (`open_session_with` gates on status). Either way
        // the user gets a bar that never moves, and — because a forced reload refuses to
        // run while `replayActive` — no amount of pulling again fixes it. Clearing the
        // handle restores the gesture; the transcript is untouched either way.
        val seq = ++reloadSeq
        main.postDelayed({
            if (seq != reloadSeq || !replayActive.value) return@postDelayed
            replayActive.value = false
            replayProgress.value = 0
            replayTotal.value = 0
            drainingHistory = false
            backgroundNotice.value = "Still loading — no open confirmation from the core; retry or reconnect"
        }, 8_000)
    }

    /** Start a chat. `mode` is `dev` for a dev session, null/blank for a plain chat.
     *
     *  A mode is a `grouse.mode` TAG written at `session/new` — our goose stores it and
     *  filters on it but has no mutation for tags, so this is the only moment a chat can
     *  become a dev chat. That is why the choice lives on the creation row, not in the chat. */
    fun newSession(
        cwd: String = "",
        kind: SessionKind = SessionKind.CHAT,
        recipeId: String? = null,
        projectId: String? = null,
        mode: String? = null,
    ) {
        if (!permitted(AgentIntent.NEW_SESSION)) return
        val gooseOnly = kind == SessionKind.ASSISTANT || recipeId != null || projectId != null
            || mode != null
        if (gooseOnly && !gooseSupported(null)) return
        newChatPendingPeer = null         // a Main new-chat supersedes a pending Roam create
        pendingOpenAssistant = false      // same as openSession: an explicit choice cancels it
        pendingAssistantRename = false
        launchQuiet = false               // a new chat is an explicit choice too
        // A fresh chat starts with an empty composer (see freshChatSeq: the draft is local to
        // the chat screen, and that screen's slot is reused when this replaces a live chat).
        freshChatSeq.value += 1
        shelveShownChat(null)
        discardRepaint(); endOpenWait()
        messages.clear(); lastSessionId = null; currentSession.value = null; clearSessionConfigState()
        voiceChatChanged()
        resetContextUsage()
        // A new chat always leaves any peer-owned session (the core clears its own routing too).
        currentRoamPeer = null
        pendingRecipeId = recipeId
        pendingProjectId = projectId
        pendingMode = mode?.takeIf { it.isNotBlank() }
        open(resume = null, kind = kind)
    }

    /** Carried to the next session/new. Consumed by open() once handed to the core, so a plain
     *  chat started afterwards does not inherit the recipe. */
    @Volatile private var pendingRecipeId: String? = null
    /** Project to file the next session under, via `session/new` `_meta.projectId` (grouse#5 P0).
     *  Consumed with [pendingRecipeId] so a later plain chat is not filed into it. */
    @Volatile private var pendingProjectId: String? = null
    /** Mode for the next session (`dev`), consumed like [pendingProjectId]: a later plain
     *  chat must not inherit it, because a mode is fixed at creation and nothing can undo it. */
    @Volatile private var pendingMode: String? = null

    /** Run a recipe: start a session from it, optionally in [cwd].
     *
     *  This is what "running" a recipe means interactively -- goose applies the recipe's
     *  extensions, settings and instructions to a real session you then talk to, rather than
     *  executing it once and discarding it. The scheduled jobs use the same recipes through the
     *  scheduler; this is the same object driven by hand. */
    fun runRecipe(recipeId: String, cwd: String? = null) =
        newSession(cwd = cwd ?: store.workingDir, kind = SessionKind.CHAT, recipeId = recipeId)

    /** Run one shell command server-side via a DIRECT tool call and report (error, output).
     *
     *  No model is involved: the core invokes developer__shell through `tools/call` on the
     *  bound session -- deterministic, exact output, near-instant. Because the session never
     *  receives a prompt it gains no messages (the old throwaway-session variant was needed
     *  only because the hand-rolled client had no direct-call path on the live wire).
     *
     *  Removed 2026-09-15 with its last caller (fetchProjectInfo): the server refuses direct
     *  tool calls outside Auto mode ("app tool calls require auto mode"), so a client-side
     *  shell round-trip is not a viable read path. A memory RPC upstream is the real fix.
     *  The `tools_call` FIFO plumbing (runToolDirect/toolCallQueue) went with it; onToolResult
     *  stays as the listener's no-op (the core emits it only in response to tools_call). */

    /** Create a project on the server.
     *
     *  Was `mkdir -p /projects/<name>` over a shell tool, because a project WAS a directory.
     *  Now it is a named source (sources/create) and nothing is created on disk, so a project
     *  can be renamed, cannot be broken by a moved mount, and means the same thing to every
     *  client.
     *
     *  Validated here rather than round-tripping: goose applies validate_skill_name -- lowercase
     *  ASCII, digits and hyphens, no leading/trailing hyphen, <=64 chars -- and returns a raw
     *  -32602 for anything else. "Cooking" is rejected, which is surprising enough to be worth
     *  saying plainly in the dialog. */
    fun createProject(rawName: String, onResult: (String?) -> Unit) {
        if (!gooseSupported(null)) {
            onResult("Projects require Goose on Main")
            return
        }
        val name = rawName.trim()
        val bad = when {
            name.isEmpty() -> "Name can't be empty."
            name.length > 64 -> "Name must be 64 characters or fewer."
            name.startsWith("-") || name.endsWith("-") -> "Name can't start or end with a hyphen."
            !name.all { it in 'a'..'z' || it in '0'..'9' || it == '-' } ->
                "Lowercase letters, digits and hyphens only — goose rejects capitals."
            projects.value.any { it.name == name } -> "A project called \"$name\" already exists."
            else -> null
        }
        if (bad != null) { onResult(bad); return }
        // sourcesCreate parks on the core runtime until the server's reply — or
        // the wire dying under it — so only the io-block below knows the
        // outcome. Report THEN: reporting up front raced `newChatInProject`'s
        // wire replacement (new_session tears the old connection down) against
        // the in-flight create, killing it mid-round-trip: "oneshot canceled",
        // no project, phantom success.
        pendingCreateError = null
        io {
            unstable.sourcesCreate("project", name, "", "")
            // on_error rides main.post too (CoreListener posts to main) and was
            // enqueued before this call returned, so reading on main is FIFO-
            // deterministic: the capture, then this.
            main.post {
                val err = pendingCreateError
                pendingCreateError = null
                onResult(err)
            }
        }
    }

    /** Delete a project and unfile its chats.
     *
     *  Chats are UNFILED rather than archived: a project is only a label now, so deleting it
     *  should not hide conversations. Removing the label leaves them in Unfiled, where they can
     *  be found and re-filed. Archiving them would make deleting a project destructive in a way
     *  its name does not suggest. */
    fun deleteProject(project: String, onResult: (String) -> Unit) {
        if (!gooseSupported(null)) {
            onResult("Projects require Goose on Main")
            return
        }
        val proj = projects.value.firstOrNull { it.id == project || it.name == project }
            ?: run { onResult("No such project."); return }
        val affected = sessions.value.filter { it.projectId == proj.id }
        affected.forEach { fileSession(it.sessionId, null) }
        io { unstable.sourcesDelete("project", proj.path) }
        projects.value = projects.value.filterNot { it.id == proj.id }   // optimistic; reply re-lists
        onResult(
            if (affected.isEmpty()) "Project deleted."
            else "Project deleted. ${affected.size} chat${if (affected.size == 1) "" else "s"} moved to Unfiled."
        )
    }

/** The assistant thread's id.
     *
     *  Priority: a cached id the list confirms, then the newest listed session titled
     *  "Assistant" (which heals a cache pointing at a thread that was superseded), then
     *  the cached id anyway — because the list is filtered and capped and can be blind to
     *  a thread that exists. See the note at the return for why that last tier matters.
     *  The roam peers keep their own Assistant threads and only serve as last-resort
     *  matches, so a peer's id can never displace the main one in the cache. */
    fun assistantSessionId(): String? {
        val cached = store.assistantSessionId
        if (cached != null && sessions.value.any { it.sessionId == cached }) return cached
        val named = sessions.value.filter { it.title == ASSISTANT_TITLE }
        val match = named.filter { peerOf(it.sessionId) == null }
            .ifEmpty { named }
            .maxByOrNull { it.updatedEpoch() }
        if (match != null) {
            store.assistantSessionId = match.sessionId   // heal the stale cache
            return match.sessionId
        }
        // NO LIST MATCH, BUT WE STILL KNOW THE ID — return it.
        //
        // This list is a cache, not the truth: the core hides every assistant-project
        // session from it, caps it at 50, and drops 0-message ones, so a live thread can
        // be absent from it while opening perfectly well. Trusting the list here is what
        // turned one tap into a blank chat: the id was known, the lookup said "no such
        // thread", and `openAssistant` minted a second empty one — on 2026-11-01 the real
        // thread had simply been filed into the assistant project (which hides it) and the
        // tab had been opening a brand-new "New Chat" ever since.
        //
        // The real staleness signal is the open FAILING (grouse#19), which is where the
        // cache is dropped — the same rule the thread-chat mapping already follows. A dead
        // id costs one tap and an explanation; a second thread costs the conversation.
        return cached
    }

    /** True when the on-screen conversation IS the privileged assistant thread. */
    val onAssistant: Boolean get() = currentSession.value != null && currentSession.value == assistantSessionId()

    @Volatile private var pendingOpenAssistant = false
    /** The screen on top, mirrored from the nav graph (`noteRoute`). */
    @Volatile private var currentRoute: String? = null

    /** MainActivity reports the top route here.
     *
     *  It covers one case now that a launch opens nothing: tapping Assistant before the
     *  session list has arrived parks that open until it does, and if the reader walks off to
     *  My Day or a project in the meantime, the parked open must not land on the screen they
     *  went to instead. */
    fun noteRoute(route: String?, drawerOpen: Boolean = false) {
        // `drawerOpen` is deliberately unused: a tap on Assistant is made FROM the drawer, so
        // opening the drawer must never cancel the parked open. It stays in the signature so
        // the shell reports both together and no caller has to re-derive the rule.
        currentRoute = route
        // A roam chat uses the SAME "chat" route as a main chat: a parked Assistant
        // open must not land over a peer's screen either.
        if ((route != null && route != "chat" && route != "landing") ||
            peerOf(currentSession.value) != null) dropDeferredAssistant()
    }

    private fun dropDeferredAssistant() {
        if (!pendingOpenAssistant) return
        pendingOpenAssistant = false
        noteApp("app: dropped the parked Assistant open (now on ${currentRoute ?: "?"})")
    }

    /** Open the privileged assistant thread; if the session list isn't loaded yet, refresh it and
     *  open as soon as it arrives (see the Sessions handler). */
    fun openAssistant() {
        if (!permitted(AgentIntent.OPEN_SESSION) || !gooseSupported(null)) return
        val id = assistantSessionId()
        if (id != null) { openSession(id, knownKind = SessionKind.ASSISTANT); return }
        // No id yet: defer until a session list arrives -- but only if one can actually arrive.
        // With no live connection, refreshSidebar() does nothing and the flag would sit armed
        // indefinitely.
        if (live) { pendingOpenAssistant = true; refreshSidebar() }
        else beginAssistantThread()
    }

    // --- Assistant-thread reset / (re)create ---
    // The reset is IN-PLACE: /clear keeps the thread's session id, so the id never changes and
    // nothing needs re-pointing. The rename-to-Assistant path only fires when a NEW thread was
    // created (no thread existed); an explicit newSession/openSession after beginAssistantThread
    // supersedes the pending rename, so a stray Ready can never title the wrong chat.
    @Volatile private var pendingAssistantRename = false

    /** Clear the assistant thread IN PLACE, keeping its session id.
     *
     *  `/clear` is a goose slash command: execute_command intercepts the literal text before any
     *  model turn and replace_conversation swaps in an empty conversation. History is discarded
     *  (unlike /compact, which summarises it), the id survives, and no cache anywhere needs
     *  updating. If the thread does not exist yet there is nothing to clear -- create it. */
    fun resetAssistant() {
        if (!permitted(AgentIntent.THREAD)) return
        val id = store.assistantSessionId ?: assistantSessionId()
        if (id != null && !gooseSupported(id)) return
        if (id == null) {
            if (!gooseSupported(null)) return
            beginAssistantThread()
            return
        }
        openSession(id, knownKind = SessionKind.ASSISTANT)
        pendingClearOnReady = id
    }

    /** Set by resetAssistant; consumed in the Ready handler once the session is live, because
     *  /clear has to be sent as a prompt ON that session. */
    private var pendingClearOnReady: String? = null

    /** Open a fresh session that will become the ASSISTANT_TITLE thread once live. */
    private fun beginAssistantThread() {
        pendingAssistantRename = true
        newSession(kind = SessionKind.ASSISTANT)
    }

    // --- Thread chats: one real conversation per thread label ---
    // A thread is a LABEL on items, not a container — but talking about one deserves
    // its own chat, so "what did we decide about the dentist" is one place instead of a
    // needle in the always-on assistant thread. The session is a normal goose session
    // (created once per label, renamed to it, remembered by id), so it has every
    // globally-enabled extension — assistant-state, k_ir, chatrecall, memory — exactly
    // as any other chat does. Nothing is scoped or faked here.

    /** The label of the conversation on screen, when that conversation IS a thread chat. */
    val currentThreadLabel: String?
        get() {
            // The MAP is the only source. It used to fall back to "the label we last asked
            // for", which leaked: when the open never landed, that label stuck and the
            // panel painted one area's cards above every later chat — including roam
            // chats, which have no thread at all.
            val cur = currentSession.value ?: return null
            val known = threadSessions.value
            for ((label, id) in known) if (id == cur) return label
            return null
        }

    /** Open the chat for `label`, creating it the first time — in the CORE, so both
     *  clients reach the SAME conversation. The chat is bound by `onThreadReady`, which
     *  is this class's ordinary `openSession` path; navigation is the caller's, so this
     *  stays testable.
     *
     *  A known label opens IMMEDIATELY from the map: the core would answer with the same
     *  id one round trip later, and waiting meant a chat that sat on "Loading…" while
     *  the panel showed a conversation nobody had opened. */
    fun openThreadChat(label: String) {
        if (!permitted(AgentIntent.THREAD) || !gooseSupported(null)) return
        // ALWAYS through the core, even when the id is already known — this used to
        // `openSession(known)` directly on the known path, which skipped
        // `Core::open_thread` and with it the notes offer. The consequence was invisible
        // and permanent: a thread created before the notes existed kept its legacy
        // one-line seed forever, because the only path that offers notes (`open_thread`)
        // was never called for a thread that already had an id. Every conversation
        // opened that way had one clipped sentence of context and the model had to
        // rediscover the area by tool call (reported 2026-11-13: "threads don't have any
        // context when replying", on threads from 11-11/11-12 while 11-14 ones were fine).
        //
        // `open_thread` itself handles both cases: a known label seeds the notes and
        // emits on_thread_ready (which binds the chat), a new one creates it first.
        core.openThread(label)
        // The panel needs the area's rows; a tap can be the first thing after launch.
        refreshTasks()
    }

    // --- My Day: assistant-state's open loops over a deterministic tool call ---
    // No model turn anywhere in this section: the tab has to open in milliseconds, and
    // assistant-state answers `state_items` in a few ms of SQLite. The core owns the calls
    // (and the hidden auto-mode session they need); the app only asks and renders.

    /** Re-read both lists. Idempotent and cheap, so the tab calls it on open, on pull-to-
     *  refresh, and after every action (the server's answer is the only truth). */
    /** Fetch one area's timeline. The CARD half comes from assistant-state over the hidden
     *  auto-mode session; the CHAT half is the displayed transcript, so the area's own
     *  conversation must be bound first (the screen does that before asking). */
    fun refreshThreadTimeline(label: String) {
        if (!gooseSupported(null)) return
        threadTimelineLabel = label
        io { core.threadTimeline(label) }
    }

    fun clearThreadTimeline() {
        threadTimelineLabel = null
        threadTimeline.value = emptyList()
    }

    /** Read the sensitivity readout, or set the level first (`""` = just read). The set
     *  lands before the preview is computed, so the numbers always match the level shown. */
    fun refreshSensitivity(level: String? = null) {
        if (!gooseSupported(null)) return
        io { core.sensitivity(level ?: "") }
    }

    fun refreshTasks() {
        if (!gooseSupported(null)) {
            tasksLoading.value = false
            return
        }
        tasksLoading.value = true
        io { core.tasksRefresh() }
        // A refresh that dies before `on_tasks` (no wire, evicted session) must not leave
        // the spinner turning forever; the failure itself arrives as an alert.
        main.postDelayed({ tasksLoading.value = false }, 15_000)
    }

    /** Paint the board this device last saw, straight off the core's disk cache, marked
     *  `cached`. Called on every open BEFORE (and independently of) a refresh: the tab
     *  used to be blank until four round trips finished, and offline it never filled at
     *  all. Does not touch [tasksLoading] — the refresh owns that. */
    fun paintTasks() {
        if (!gooseSupported(null)) return
        io { core.tasksPaint() }
    }

    /** Close an item: `done` (it happened), `dropped` (it no longer matters) or `expired`.
     *  [resolution] is the one line that keeps the next briefing from re-raising it. */
    /** Open the chat about one board row: its own ISSUE chat, created the first time and
     *  opened with that row's context (`Core::open_issue`). The composer is not seeded; the
     *  chat already knows which item it is about. */
    fun discussItem(t: TaskItem) {
        if (!permitted(AgentIntent.THREAD) || !gooseSupported(null)) return
        pendingDraft.value = ""
        core.openIssue(t.id)
        refreshTasks()
    }

    /** Text from the + box waiting for its new issue chat to open; sent as that chat's
     *  first message by `onThreadReady`. One at a time: a second + replaces the first. */
    private var pendingIssuePrompt: String? = null

    /** The + box: the core creates a board item from [text] and opens its issue chat. */
    fun newIssue(text: String) {
        if (!permitted(AgentIntent.THREAD) || !gooseSupported(null)) return
        val t = text.trim()
        if (t.isEmpty()) return
        pendingIssuePrompt = t
        core.newIssue(t)
    }

    fun closeTask(id: String, state: String, resolution: String) {
        if (!gooseSupported(null)) return
        io { core.taskClose(id, state, resolution) }
    }

    /** Silence an item until [until] (ISO instant). The server keeps it in the OPEN set —
     *  snoozed is "still open, just quiet" — so the row comes back with `snoozeUntil` set
     *  and the screen is what groups it under Snoozed. Snoozing until a time that has
     *  already passed is the way back out: the server wakes it on the next rank. */
    fun snoozeTask(id: String, until: String, reason: String) {
        if (!gooseSupported(null)) return
        io { core.taskSnooze(id, until, reason) }
    }

    /** What the user did about an item: `acted` closes it, `dismissed` snoozes a week,
     *  `wrong` halves its confidence, `muted` silences it for a month. */
    fun reactTask(id: String, reaction: String) {
        if (!gooseSupported(null)) return
        io { core.taskReact(id, reaction) }
    }

    /** What the user did with a row's prepared work: `used` (it was copied) or
     *  `dismissed`. [hash] is the hash of the text the card showed; the server refuses a
     *  verdict on any other version. The row itself stays open either way. */
    /** The Send tap on a drafted reply, after the card's confirmation: the core checks
     *  with assistant-state, runs the one mail action and reports back. */
    fun sendPrepared(id: String, p: Prepared) {
        if (!gooseSupported(null)) return
        runCatching { android.util.Log.i("GrouseCore", "sending the prepared reply on $id") }
        io { core.preparedSend(id, p.hash, p.sendTo, p.sendCc) }
    }

    fun decidePrepared(id: String, hash: String, verdict: String) {
        if (!gooseSupported(null)) return
        io { core.preparedDecide(id, hash, verdict) }
    }

    /** One tap on a decision card: the choice goes to assistant-state, which closes
     *  the question and records WHICH option was taken. My Day refreshes when the core
     *  emits the new board. */
    fun answerDecision(id: String, option: String) {
        if (!gooseSupported(null)) return
        io { core.decisionAnswer(id, option) }
    }

    /** Send from My Day's composer into the always-on assistant thread. `send` routes by
     *  the on-screen chat, so the thread has to be current first; a prompt that cannot go
     *  out yet is parked by `dispatch` and flushed on Ready, so this is safe mid-connect. */
    fun askAssistant(text: String) {
        if (!permitted(AgentIntent.SEND) || !gooseSupported(null)) return
        if (text.isBlank()) return
        val id = assistantSessionId() ?: run { openAssistant(); return }  // no thread yet: create it
        if (!onAssistant) openAssistant()
        if (currentSession.value == id) send(text)
    }

    /** A full replay's progress from the core (`onReplayProgress`). Only the chat
     *  on screen owns the bar — a background replay must not paint here. */
    private fun onCoreReplayProgress(sessionId: String, loaded: Int, total: Int, done: Boolean) {
        val current = currentSession.value
        if (current != null && sessionId != current) return
        // The core answered, so the watchdog has nothing to disarm.
        reloadSeq++
        replayProgress.value = loaded
        replayTotal.value = total
        replayActive.value = !done
        if (done) replayDoneTick.value++   // the typed end of a full replay
    }

    private fun onCoreTasks(json: String) {
        val root = try { Json.parseToJsonElement(json) as? JsonObject } catch (e: Exception) { null }
        if (root == null) {
            tasksLoading.value = false
            tasksLoaded.value = false
            tasksError.value = "My Day: unreadable reply from the server"
            return
        }
        // A cached board is the LAST answer, replayed so the tab is not blank while the
        // refresh runs: paint the rows but keep saying "refreshing" (and keep the
        // watchdog alive), because the live envelope is still on its way.
        val cached = (root["cached"] as? JsonPrimitive)?.booleanOrNull == true
        if (!cached) tasksLoading.value = false
        openTasks.value = parseTasks(root["open"])
        doneTasks.value = parseTasks(root["done"])
        handedTasks.value = parseAgentTasks(root["tasks"])
        // The thread map, replaced wholesale: it is the CORE's (and the server's), and
        // this app only mirrors it so the chat screen can name the conversation on
        // screen. Absent on a core that predates it, which reads as "no conversations
        // mapped" and falls back to the label the last open asked for.
        (root["threads"] as? JsonObject)?.let { map ->
            threadSessions.value = map.entries.mapNotNull { (label, v) ->
                v.jsonPrimitive.contentOrNull?.takeIf { it.isNotBlank() }?.let { label to it }
            }.toMap()
        }
        val errors = root["errors"] as? JsonObject
        tasksError.value = errors?.entries?.joinToString("\n") { (section, msg) ->
            "$section: ${msg.jsonPrimitive.contentOrNull ?: "failed"}"
        }?.takeIf { it.isNotBlank() }
        tasksLoaded.value = !cached && tasksError.value == null
    }

    /** One section of the envelope. The rows are already projected by the core
     *  (`tasks.rs` KEPT_FIELDS), so this is a plain read, not a filter. */

/** The decision a row carries, if any: `meta.decision` written by `state_ask`. A
 *  server older than the field sends no `meta.decision`, which reads as an ordinary
 *  item rather than as a broken card. */
private fun decisionFrom(el: kotlinx.serialization.json.JsonElement?): Decision? {
    // The DECISION object itself (the core lifts `meta.decision` to a top-level
    // `decision`; tasks.rs slim drops the meta map as payload bulk). A row without one
    // is an ordinary item.
    val d = el as? JsonObject ?: return null
    val options = (d["options"] as? JsonArray)?.mapNotNull { el ->
        val o = el as? JsonObject ?: return@mapNotNull null
        val label = o["label"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
        DecisionOption(
            id = o["id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
            label = label,
            effect = o["effect"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        )
    }.orEmpty()
    if (options.isEmpty()) return null
    return Decision(
        id = d["id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        question = d["question"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        options = options,
        default = d["default"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        state = d["state"]?.jsonPrimitive?.contentOrNull ?: "open",
    )
}

    private fun parseTasks(el: kotlinx.serialization.json.JsonElement?): List<TaskItem> {
        val arr = el as? JsonArray ?: return emptyList()
        return arr.mapNotNull { row ->
            val o = row as? JsonObject ?: return@mapNotNull null
            val id = o["id"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            TaskItem(
                id = id,
                kind = o["kind"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                state = o["state"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                title = o["title"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                detail = o["detail"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                owner = o["owner"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                dueAt = o["due_at"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                salience = o["salience"]?.jsonPrimitive?.contentOrNull?.toDoubleOrNull() ?: 0.0,
                resolution = o["resolution"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                snoozeUntil = o["snooze_until"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                // The core already normalised `thread` to one label (schema v3; it folds an
                // older server's `{slug, title}` down to this string), so there is nothing
                // shape-dependent left to do here.
                thread = o["thread"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                // The stamps My Day's timeline is drawn from (ISO instants, UTC). The
                // core keeps them in its projection; a server older than the field just
                // sends nothing, which reads as "no date" rather than as "today".
                firstSeen = o["first_seen"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                lastSeen = o["last_evidence"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                closedAt = o["closed_at"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                // `decision` is the core's projection of `meta.decision`; the meta
                // lookup is the pre-projection fallback.
                decision = decisionFrom(o["decision"] ?: (o["meta"] as? JsonObject)?.get("decision")),
                // The core's projection of `meta.prepared`, already cut to what a card draws.
                prepared = preparedFrom(o["prepared"]),
                // The core's projection of `meta.ball` / `meta.ball_since`.
                waitingSince = o["waiting_since"]?.jsonPrimitive?.contentOrNull.orEmpty(),
            )
        }
    }

    /** The `tasks` section: work handed over, not items. Absent on a server older
     *  than assistant-state v4, which reads as "nothing was handed over" — the
     *  envelope's `errors.tasks` is what distinguishes the two. */
    private fun parseAgentTasks(el: kotlinx.serialization.json.JsonElement?): List<AgentTask> {
        val arr = el as? JsonArray ?: return emptyList()
        return arr.mapNotNull { row -> (row as? JsonObject)?.let(::agentTaskFrom) }
    }

    // --- Server-side goose config (global config.yaml, edited over ACP) ---
    /** Current server values, populated by loadServerConfig(); empty until read. */
    val serverContextLimit = mutableStateOf("")
    val serverFastModel = mutableStateOf("")
    /** Generic mirror of config/read replies, keyed by config key — the phone-writable
     *  server settings channel (schedule times, etc.). Left as-is for the provider pickers. */
    val serverConfig = mutableStateMapOf<String, String>()

    /** The advisor's pin as the SERVER holds it (Settings → Dev, and per endpoint). Both
     *  blank = "the chat's own model", which is the unset state — not a value the app invents.
     *  Filled from onConfigValue, so every path (load, optimistic write, confirming read)
     *  funnels through one place. */
    val advisorModel = mutableStateOf("")
    val advisorProvider = mutableStateOf("")

    /** Each endpoint's advisor pin, keyed by roam label. Separate from [serverConfig] on
     *  purpose: a peer's reply arrives on the same callback as the main server's, and filing
     *  it globally would repaint the main row with another box's value. */
    private val peerConfig = mutableStateMapOf<String, MutableMap<String, String>>()

    /** The endpoint a config read in flight belongs to. The callback carries no peer identity
     *  (the core asks one endpoint at a time by contract), so this marker is the only thing
     *  telling onConfigValue where to file the reply. */
    private var pendingPeerConfigRead: String? = null

    /** Keys still expected for [pendingPeerConfigRead]. readAdvisorFor issues TWO reads, so
     *  the marker has to survive the first reply; it clears when the second lands. Matched on
     *  the key rather than counted, because a stray reply for any other key must not be filed
     *  as the peer's — and every config call runs on the single-threaded `io` executor, so
     *  replies arrive in issue order and cannot interleave with a later global read. */
    private val pendingPeerConfigKeys = mutableSetOf<String>()

    // --- Goose config settings (global config.yaml + secrets), edited from Settings ---
    /** Full key/value mirror backing the Goose config list. Secret keys carry the app-side
     *  `secret:` prefix so an ordinary key and a secret of the same name stay distinct;
     *  the prefix is stripped before any call into core. */
    val gooseConfig = mutableStateMapOf<String, String>()
    /** One flag for the config screens (list/detail), including writes and confirming reads. */
    val configBusy = mutableStateOf(false)
    /** Secret keys this client has learned. read-all cannot enumerate them, so refresh
     *  re-reads the ones we know; the core's response is namespaced and needs no hint here. */
    private val knownSecretConfigKeys = mutableSetOf<String>()

    /**
     * The boundary switch: everything grouse adds that stock goose does not have. OFF is a
     * plain goose client, and the CORE enforces it (assistant calls, the advisor, tool-run
     * labels and the grouse session tags), not just this UI.
     */
    val features = mutableStateOf(store.features)
    fun setFeatures(on: Boolean) {
        store.features = on
        features.value = on
        core.setFeatures(on)
        syncProjectGates()
    }

    /** Sub-switch under [features]: the versioned grouse-tools MCP contract. */
    val grouseToolsEnabled = mutableStateOf(store.grouseTools)
    fun setGrouseToolsEnabled(on: Boolean) {
        store.grouseTools = on
        grouseToolsEnabled.value = on
        core.setGrouseTools(on)
        syncProjectGates()
        if (!on) Push.disable(appContext)
    }

    /** Opt in to project memory and versioned project instructions. */
    val projectsEnabled = mutableStateOf(store.projectsEnabled)
    private fun syncProjectGates() {
        unstable.setProjectGates(store.features, store.grouseTools, store.projectsEnabled)
    }
    fun setProjectsEnabled(on: Boolean) {
        store.projectsEnabled = on
        projectsEnabled.value = on
        core.setProjectsEnabled(on)
        syncProjectGates()
    }

    /** Install the same release's stdio server on the CONNECTED Goose server. */
    fun installGrouseToolsStdio() {
        if (!gooseSupported(null)) return
        if (!live) {
            noteApp("grouse-tools install refused: not connected")
            return
        }
        extensionsBusy.value = true
        io { unstable.installGrouseToolsStdio() }
    }

    /** Sub-switch under [features]: the assistant stack only. */
    val assistantEnabled = mutableStateOf(store.assistantEnabled)
    fun setAssistantEnabled(on: Boolean) {
        store.assistantEnabled = on
        assistantEnabled.value = on
        core.setAssistantStack(on)
        writeServerConfig("ASSISTANT_ENABLED", if (on) "true" else "false")
    }

    /** Read + write server-side goose config. */
    fun readServerConfig(vararg keys: String) {
        if (!gooseSupported(null)) return
        io { keys.forEach { unstable.configRead(it) } }
    }
    fun writeServerConfig(key: String, value: String) {
        if (!gooseSupported(null)) return
        io { unstable.configUpsert(key, value) }
        serverConfig[key] = value   // optimistic
    }

    /** Read the app-editable global goose settings so Settings can show current values. */
    fun loadServerConfig() {
        if (mainCapabilities?.gooseSupport != true) return
        io {
            unstable.configRead("GOOSE_CONTEXT_LIMIT")
            unstable.configRead("GOOSE_FAST_MODEL")
            // The advisor pin is server config like the rest, but it is read from the
            // endpoint that owns the chat at mint time — reading it here is only so the
            // settings row can say what it is before the user opens the sheet.
            unstable.configRead(ADVISOR_MODEL_KEY)
            unstable.configRead(ADVISOR_PROVIDER_KEY)
        }
    }

    /** Upsert a global goose setting (takes effect for NEW sessions/tasks), then re-read to confirm. */
    fun setServerConfig(key: String, value: String) {
        if (!gooseSupported(null)) return
        // Optimistic: reflect the selection immediately so the picker shows it chosen even
        // before the async read confirms (mirrors writeServerConfig). The read below updates
        // it to the server's canonical value when it differs.
        serverConfig[key] = value
        io {
            unstable.configUpsert(key, value)
            unstable.configRead(key)
        }
    }

    // --- Advisor model (gh #49): server config, global and per roam endpoint) ---

    /** Pin the advisor's model. [provider] blank means "whatever provider serves that model"
     *  — the model id alone is often enough, and a wrong provider pin is worse than none. The
     *  pin is applied when the next review's hidden session is minted, so nothing needs a
     *  reconnect; the reads below are only confirmation. */
    fun setAdvisorModel(provider: String, model: String) {
        if (!gooseSupported(null)) return
        advisorProvider.value = provider   // optimistic, like setServerConfig
        advisorModel.value = model
        io {
            unstable.configUpsert(ADVISOR_MODEL_KEY, model)
            if (provider.isBlank()) unstable.configRemove(ADVISOR_PROVIDER_KEY, false)
            else unstable.configUpsert(ADVISOR_PROVIDER_KEY, provider)
            unstable.configRead(ADVISOR_MODEL_KEY)
            unstable.configRead(ADVISOR_PROVIDER_KEY)
        }
    }

    /** Back to "the chat's own model". Both keys are DELETED: an empty string is a model id
     *  no provider has, not an absent pin. The confirming reads report "" for a removed key,
     *  which is exactly the blank state. */
    fun clearAdvisorModel() {
        if (!gooseSupported(null)) return
        advisorProvider.value = ""
        advisorModel.value = ""
        io {
            unstable.configRemove(ADVISOR_MODEL_KEY, false)
            unstable.configRemove(ADVISOR_PROVIDER_KEY, false)
            unstable.configRead(ADVISOR_MODEL_KEY)
            unstable.configRead(ADVISOR_PROVIDER_KEY)
        }
    }

    /** Each endpoint's provider inventory, keyed by roam label — what the endpoint's advisor
     *  picker lists (its OWN box's providers and models, not Main's). Kept apart from
     *  [providers] for the same reason [peerConfig] is kept apart from [serverConfig]: a peer
     *  reply must never repaint the shared screens with another box's catalog. */
    val peerProviders = mutableStateMapOf<String, List<ProviderInfo>>()

    /** Ask ONE endpoint for its provider inventory (`_goose/unstable/providers/list`). The
     *  answer arrives as its own event ([onPeerProviders]), so no marker is needed — unlike
     *  the config reads, the reply cannot be mistaken for Main's. */
    fun refreshProvidersForEndpoint(peer: String) {
        if (peer.isBlank()) return
        if (capabilitiesForEndpoint("roam:$peer")?.gooseSupport != true) return
        io { unstable.providersRefreshFor(peer) }
    }

    fun loadAdvisorProvidersFor(peer: String) = refreshProvidersForEndpoint(peer)

    private fun onPeerProviders(peer: String, json: String) {
        if (peer.isBlank()) return
        peerProviders[peer] = nextProviders(peerProviders[peer].orEmpty(), json)
    }

    /** Read one endpoint's advisor pin into [peerConfig]. The marker is armed BEFORE the
     *  calls so an offline endpoint (which answers on_error, not a value) cannot leave a
     *  reply unattributed — the keys simply never arrive and the next read re-arms it. */
    fun readAdvisorFor(peer: String) {
        if (capabilitiesForEndpoint("roam:$peer")?.gooseSupport != true) return
        if (peer.isBlank()) return
        pendingPeerConfigRead = peer
        pendingPeerConfigKeys.clear()
        pendingPeerConfigKeys.add(ADVISOR_MODEL_KEY)
        pendingPeerConfigKeys.add(ADVISOR_PROVIDER_KEY)
        io {
            unstable.configReadFor(peer, ADVISOR_MODEL_KEY, false)
            unstable.configReadFor(peer, ADVISOR_PROVIDER_KEY, false)
        }
    }

    /** One endpoint's pin as last read: (provider, model). Blank pair = unset (its chat's
     *  own model), or "not read yet" — the sheet reads on open, so the difference is one
     *  round trip, not a claim the app can make up. */
    fun advisorFor(peer: String): Pair<String, String> {
        val row = peerConfig[peer] ?: return "" to ""
        return row[ADVISOR_PROVIDER_KEY].orEmpty() to row[ADVISOR_MODEL_KEY].orEmpty()
    }

    /** Pin one endpoint's advisor model. A blank field is the same DELETE "server default"
     *  is everywhere else, so clearing either half is expressible from the same Save. */
    fun setAdvisorFor(peer: String, provider: String, model: String) {
        if (peer.isBlank() || capabilitiesForEndpoint("roam:$peer")?.gooseSupport != true) return
        val row = peerConfig.getOrPut(peer) { mutableStateMapOf() }
        row[ADVISOR_PROVIDER_KEY] = provider   // optimistic, same as the global row
        row[ADVISOR_MODEL_KEY] = model
        io {
            if (model.isBlank()) unstable.configRemoveFor(peer, ADVISOR_MODEL_KEY, false)
            else unstable.configUpsertFor(peer, ADVISOR_MODEL_KEY, model, false)
            if (provider.isBlank()) unstable.configRemoveFor(peer, ADVISOR_PROVIDER_KEY, false)
            else unstable.configUpsertFor(peer, ADVISOR_PROVIDER_KEY, provider, false)
        }
        readAdvisorFor(peer)   // queued after the writes on the same executor: the read IS the confirm
    }

    /** Back to the endpoint's chat's own model — both keys deleted there, never blanked. */
    fun clearAdvisorFor(peer: String) {
        if (peer.isBlank() || capabilitiesForEndpoint("roam:$peer")?.gooseSupport != true) return
        peerConfig.getOrPut(peer) { mutableStateMapOf() }.clear()
        io {
            unstable.configRemoveFor(peer, ADVISOR_MODEL_KEY, false)
            unstable.configRemoveFor(peer, ADVISOR_PROVIDER_KEY, false)
        }
        readAdvisorFor(peer)
    }

    /** Reload the whole config surface. Clear first so a key removed from another client does
     *  not linger as if it were still set; the callbacks repopulate it on the main looper.
     *  read-all covers ORDINARY keys only (core contract), so re-read the secrets we know about
     *  rather than letting them disappear from the list on every refresh. */
    fun refreshGooseConfig() {
        if (!gooseSupported(null)) return
        val secrets = knownSecretConfigKeys.toList()
        gooseConfig.clear()
        configBusy.value = true
        io {
            unstable.configReadAll()
            secrets.forEach { unstable.configReadEx(it, true) }
        }
    }

    /** Read one key from either config.yaml or its `secrets:` section. The core echoes the
     *  answer through on_config_value; remember the secret-ness while the read is in flight. */
    fun readGooseConfigKey(key: String, isSecret: Boolean) {
        if (!gooseSupported(null)) return
        val bare = key.trim()
        if (bare.isEmpty()) return
        configBusy.value = true
        io { unstable.configReadEx(bare, isSecret) }
    }

    /** Write one value, then re-read it: the read is the only confirmation that the server
     *  accepted the upsert (config/upsert itself has no reply worth displaying). */
    fun setGooseConfigValue(key: String, value: String, isSecret: Boolean) {
        if (!gooseSupported(null)) return
        val bare = key.trim()
        if (bare.isEmpty()) return
        if (isSecret) knownSecretConfigKeys.add(bare)
        if (!isSecret) gooseConfig[gooseConfigEntryKey(bare, false)] = value   // optimistic, like writeServerConfig
        configBusy.value = true
        io {
            unstable.configUpsertEx(bare, value, isSecret)
            unstable.configReadEx(bare, isSecret)
        }
    }

    /** Delete a key, then refresh the whole mirror (a remove has no value callback of its own).
     *  The single-threaded `io` executor makes the remove land before the read-all is queued. */
    fun removeGooseConfigValue(key: String, isSecret: Boolean) {
        if (!gooseSupported(null)) return
        val bare = key.trim()
        if (bare.isEmpty()) return
        configBusy.value = true
        if (isSecret) knownSecretConfigKeys.remove(bare)
        io { unstable.configRemove(bare, isSecret) }
        refreshGooseConfig()
    }

    fun setOption(configId: String, value: String) {
        // Only the established global picks are persistent defaults. In particular, a
        // session's boolean switch must not become a global default on another chat.
        val kind = config.value.firstOrNull { it.id == configId }?.kind ?: "unknown"
        if (shouldPersistConfigOption(configId, kind)) store.saveOption(configId, value)
        core.setConfigOption(configId, value)
    }

    fun send(text: String, images: List<ImageBlock> = emptyList(), files: List<FileBlock> = emptyList()) {
        if (!permitted(AgentIntent.SEND)) return
        // The core echoes the prompt into the transcript itself: the wire carries
        // no user_message_chunk for our own send, so the core keeps its own copy
        // (otherwise the question is never recorded, and a reopen that trusts the
        // cache shows the replies with the questions missing). The item carries
        // only an attachment COUNT — the pixels are matched back to the echoed row
        // here, which renders the thumbnail(s), not a "[📎 N]" placeholder.
        // (A reloaded session replays text; images are never reconstructed.)
        if (images.isNotEmpty() || files.isNotEmpty()) {
            pendingAttachments.getOrPut(text) { ArrayDeque() }.addLast(images to files)
        }
        busy.value = true
        lastMessageUsage.value = null   // stale stats from the previous turn shouldn't linger
        dispatch(text, images, files)
        // AFTER dispatch: that is what puts the turn in `inFlight` (or the prompt in the
        // queue), which is the predicate. Armed now rather than at the background edge so
        // a Recents swipe mid-turn cannot take an unprotected process (gh#121).
        syncService()
    }

    private fun dispatch(text: String, images: List<ImageBlock>, files: List<FileBlock> = emptyList()) {
        // `ready` gate: between reconnect and replay-complete the socket is live but has no
        // bound session — a send in that window used to ERROR ("not ready — no session")
        // instead of queueing, which was the visible "app must reconnect" failure. Queue;
        // the Ready handler flushes.
        // The gate is the CHAT's wire, not the main socket: a roam chat rides its own iroh
        // connection and must still send while the main connection is down. It is also the
        // core's BOUND session: sending while the core is bound elsewhere is silently
        // rejected (`expect` mismatch in try_send_prompt), leaving the bubble without a turn
        // forever. Anything that cannot go out now is queued — see the flush on the main
        // Ready and on a peer's `ready`.
        val targetSid = currentSession.value
        val targetPeer = peerOf(targetSid)
        val wireReady = if (targetPeer != null) roamStatus[targetPeer] == "ready" else online.value
        if (targetSid != null && wireReady && core.activeSessionId() == targetSid) {
            // A run is a per-session/connection thing. Only a follow-up send in the SAME
            // session that owns the in-flight turn may steer into it; a send in a DIFFERENT
            // session (or none) starts its own run there — it must not block on or steer a
            // turn that lives on another connection and will never RunEnded on this one.
            val sameTurn = turnInFlight && turnInFlightSession == targetSid
            if (!sameTurn) {
                turnInFlight = true
                turnInFlightSession = targetSid
                inFlight.add(targetSid)
                if (currentSession.value != null) store.pendingPushSessionId = currentSession.value
                sendPromptBlocks(text, images, files, expect = targetSid)
                return
            }
            // Same session's turn is running. The message is PARKED, not steered: a steer
            // REDIRECTS the answer being written, so it has to be the user's explicit choice
            // — the "Steer" button on the queued card (steerQueued) — never a side effect of
            // pressing send while a reply streams. A queued prompt is delivered when this
            // turn ends; an attachment-carrying one can only ever be delivered that way
            // (a steer carries text only).
            if (core.turnInFlight(targetSid) || activeRunId != null) {
                enqueue(PendingSend(text, images, files, targetSid))
            } else {
                // We believe a turn is running, the server reports no live run id, AND the
                // core has already closed its turn: nothing is coming to drain the queue, so
                // queueing here would park this message until the user pressed Stop (it just
                // did that to the previous send). Release the stale turn and send now.
                inFlight.remove(targetSid)
                turnInFlight = true
                turnInFlightSession = targetSid
                inFlight.add(targetSid)
                sendPromptBlocks(text, images, files, expect = targetSid)
            }
        } else {
            // Not live / not ready (initial connect or silent reconnect window): queue and
            // let the core's own reconnect deliver the flush. The resume's replay wipes the
            // local transcript (including this just-added bubble); Ready re-adds the queued
            // bubbles on top of the rebuilt history.
            enqueue(PendingSend(text, images, files, targetSid))
        }
    }

    /** Build a Prompt and hand it to the core. The core rejects a send whose `expect` session
     *  mismatches its bound session — silently, so the mismatch is surfaced here instead. */
    private fun sendPromptBlocks(text: String, images: List<ImageBlock>, files: List<FileBlock> = emptyList(), expect: String?) {
        // Last funnel before core.sendPrompt: covers queued drains, /clear and /compact too.
        if (!permitted(AgentIntent.SEND)) return
        val slashSession = expect ?: currentSession.value
        if ((text.trim() == "/compact" || text.trim() == "/clear") &&
            (slashSession == null || !gooseSupported(slashSession))) return
        noteApp("app: send expect=$expect current=${currentSession.value}")
        val blocks = mutableListOf<PromptBlock>()
        if (text.isNotBlank()) blocks.add(PromptBlock.Text(text))
        images.forEach { img -> blocks.add(PromptBlock.Image(img.mimeType, img.dataB64)) }
        // Files deliberately add NO block here. The core uploads each one and
        // appends its own `resource_link`; a `resource` block with a blob is
        // dropped by goose without a word, which is the bug this replaced.
        if (blocks.isEmpty() && files.isEmpty()) {
            if (expect != null) inFlight.remove(expect)
            if (expect == null || expect == currentSession.value) {
                busy.value = false
                turnInFlight = false
                turnInFlightSession = null
            }
            return
        }
        // Hold the CPU from the moment the prompt leaves the app, not from the
        // first activeRun callback: the screen can be off before goose replies.
        wake.acquire(expect ?: "<none>", "send", "1")
        // A new prompt supersedes any reply still being spoken. In conversation mode
        // bump the epoch so the FIRST chunk of this new turn is the first one we
        // speak; outside it, a plain stop is enough.
        if (voiceState.value != VoiceState.IDLE) nextVoiceGeneration() else speaker.stop()
        // The next bubble to stream is a NEW one; the reply on screen is finished.
        streamingRowId.value = null
        // Conversation mode: the model's first word is a second or more away, so arm
        // the spoken filler to cover the silence. The reply cancels it; a turn that
        // never speaks (an error) is caught by RunEnded.
        replyStarted = false
        main.removeCallbacks(thinkingFiller)
        if (voiceState.value != VoiceState.IDLE) main.postDelayed(thinkingFiller, THINKING_FILLER_MS)
        val prompt = Prompt(blocks)
        val exp = expect?.let { SendExpect(it) }
        // A prompt WITH IMAGES is the blocking case: the core's image policy decodes,
        // resizes and re-encodes every one inside this FFI call, which froze the composer
        // until it returned (gh #53). That call — and only that call — moves off the
        // caller's thread; a text prompt stays synchronous so Stop cannot overtake it on
        // the intents queue. Everything else here is caller-thread state bookkeeping.
        val blocking = images.isNotEmpty()
        if (files.isEmpty()) {
            if (blocking) io { core.sendPrompt(prompt, exp) } else core.sendPrompt(prompt, exp)
        } else {
            // Streaming sources: the core pulls 8 MiB at a time, so a 100 MB
            // file never exists as a whole in either language.
            val sources = mutableListOf<UriFileSource>()
            val failures = mutableListOf<String>()
            files.forEach { f ->
                try {
                    sources.add(UriFileSource(appContext.contentResolver, f.uri, f.name, f.mimeType))
                } catch (error: Exception) {
                    failures.add("${f.name}: ${error.message ?: error.javaClass.simpleName}")
                }
            }
            if (failures.isNotEmpty()) {
                // Preparing one source must not silently discard the others (or
                // turn a failed attachment prompt into a text-only prompt).
                sources.forEach { it.close() }
                val detail = failures.joinToString("; ").take(180)
                val message = "Could not prepare ${files.size} attachment(s): $detail — the message was NOT sent"
                noteApp("app: $message")
                if (expect != null) inFlight.remove(expect)
                if (expect == null || expect == currentSession.value) {
                    busy.value = false
                    turnInFlight = false
                    turnInFlightSession = null
                }
                wake.release(wakeOwnerKey("send", expect ?: "<none>", "1"), "attachment-prepare-failed")
                main.removeCallbacks(thinkingFiller)
                val pending = pendingAttachments[text]
                val pair = images to files
                if (pending != null) {
                    val index = pending.indexOfFirst { it == pair }
                    if (index >= 0) pending.removeAt(index)
                    if (pending.isEmpty()) pendingAttachments.remove(text)
                }
                backgroundNotice.value = message
                syncService()
                return
            }
            // Every file produced a source. The core uploads asynchronously; the
            // only synchronous cost is the image policy with photos.
            if (blocking) io { core.sendPromptWithFiles(prompt, sources, exp) }
            else core.sendPromptWithFiles(prompt, sources, exp)
        }
    }

    /** Send once connected — used by notification replies, which may arrive disconnected.
     *  Without a session id the reply belongs to the chat on screen (the historical call). */
    fun sendWhenReady(text: String) = sendWhenReady(text, null)

    /**
     * Send a notification reply to the chat that ALERTED, not to whatever is on screen now.
     * A reply cannot go out until the core has bound its session (dispatch rejects a send
     * whose expected session differs from the bound one), so park it in that chat's queue
     * and open the chat; that chat's Ready — main or peer — is the drain that sends it.
     */
    fun sendWhenReady(text: String, sessionId: String? = null) {
        // Notification replies enter here (ReplyReceiver). One policy only: the same gate
        // send()/openSession() use — a locked phone neither sends nor parks a reply.
        if (!permitted(AgentIntent.SEND)) return
        val target = sessionId?.takeIf { it.isNotBlank() }
        if (target == null || target == currentSession.value) {
            send(text)
            return
        }
        noteApp("app: notification reply parked for $target (shown ${currentSession.value})")
        enqueue(PendingSend(text, emptyList(), emptyList(), target))
        openSession(target)
    }

    /**
     * Promote one parked message into the running turn ("steer"). This REDIRECTS the reply
     * being written — the agent stops what it was saying and answers this instead — which is
     * why it is a deliberate tap on a queued card rather than what send does mid-turn.
     *
     * Text only: a steer carries no blocks, so a message with attachments keeps waiting for
     * the turn to end rather than silently losing its images. Silently dropping input is the
     * one outcome this queue exists to prevent.
     */
    fun steerQueued(id: Long) {
        if (!permitted(AgentIntent.SEND)) return
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        val run = activeRunId ?: return
        val i = pendingSends.indexOfFirst { it.id == id && it.sessionId == sid }
        if (i < 0) return
        val p = pendingSends[i]
        if (p.steering) return   // already in flight — a second tap must not re-steer it
        if (p.text.isBlank() || p.images.isNotEmpty() || p.files.isNotEmpty()) return
        // The row STAYS (flagged, not removed) until the core proves the steer landed or
        // the turn ends and it reverts: gh #54 — removing it at the tap left no sign a
        // steer was pending, and a steer that failed silently lost the text with the card.
        pendingSends[i] = p.copy(steering = true)
        publishQueue(sid)
        noteApp("app: steer queued #$id (run $run)")
        // A steer IS this chat's turn continuing: mark it in flight rather than busy-only, or
        // the turn-end bookkeeping below would treat the reply as belonging to no one.
        inFlight.add(sid)
        turnInFlight = true
        turnInFlightSession = sid
        busy.value = true
        io { unstable.steer(p.text, run) }
    }

    /** Drop every `steering` row of ONE chat whose text the core has echoed back as a user
     *  row — that echo is the only confirmation a steer landed that exists today. Called
     *  after each transcript update; the chat's rows ARE `messages` (cleared on open), so
     *  the text comparison is scoped to the chat on screen. */
    private fun confirmSteers(sessionId: String?) {
        if (pendingSends.none { it.steering && it.sessionId == sessionId }) return
        val userTexts = messages.asSequence()
            .filter { it.role == "user" }
            .map { it.text.trim() }
            .toSet()
        if (userTexts.isEmpty()) return
        val before = pendingSends.size
        pendingSends.removeAll { it.sessionId == sessionId && it.steering && it.text.trim() in userTexts }
        if (pendingSends.size != before) {
            noteApp("app: steer confirmed (${before - pendingSends.size} landed) sid=$sessionId")
            // Default target: repaint the cards of the chat ON SCREEN (the drain paths in
            // this class publish the same way), never paint a background chat's queue here.
            publishQueue()
        }
    }

    /** Put still-`steering` rows of ONE chat back into the queue. A steer that did not land
     *  must become visible again rather than stay stuck behind a spinner: this is the
     *  revert edge for a turn ending, a chat switch, or a lost wire. */
    private fun revertSteers(sessionId: String?) {
        if (pendingSends.none { it.steering && it.sessionId == sessionId }) return
        for (j in pendingSends.indices) {
            val q = pendingSends[j]
            if (q.sessionId == sessionId && q.steering) pendingSends[j] = q.copy(steering = false)
        }
        noteApp("app: steer reverted to queued sid=$sessionId")
        publishQueue()
    }

    /** Drop one parked message without sending it (the card's ✕). */
    fun cancelQueued(id: Long) {
        val i = pendingSends.indexOfFirst { it.id == id }
        if (i < 0) return
        pendingSends.removeAt(i)
        publishQueue()
    }

    fun setForeground(fg: Boolean) {
        appForeground = fg
        noteApp("app: lifecycle fg=$fg service=$serviceRunning wake=${wake.snapshot()}")
        if (fg) {
            notifier.cancelAlert()
            // The core owns reconnect + remote-change resync while the PROCESS
            // is alive — but a backgrounded Android froze or killed us first,
            // and the core's backoff budget can be spent by the time we're
            // thawed. Foreground return is the one moment that can always act,
            // so it re-arms the app's own schedule: main socket and roam peers.
            if (live) {
                refreshModels()
            }
            endRetry(MAIN_RETRY_KEY)   // waking up is a fresh chance, not the tail of the last one
            linkFailed.value = false   // ... including out of a red dot
            autoReconnectMain()
            // Before the re-dial below: a thawed endpoint still holds the paths and relay
            // connection it had when it was frozen, and a peer asleep in its backoff would
            // otherwise wait out the rest of that sleep (see nudgeRoam).
            nudgeRoam("foreground")
            redialFallenRoamPeers()
            reconcileHiddenWork()   // a frozen process may have missed a hidden-work edge
            syncService()   // a turn in flight keeps the hold even while visible (gh#121)
        } else {
            // The microphone and spoken replies must never outlive the visible app.
            main.post { if (voiceState.value != VoiceState.IDLE) stopVoice("background") }
            // Leaving the foreground is the last reliable moment before Android
            // may reclaim the process. The core saves the main session on ready
            // and at the end of a turn, and a peer saves when its session closes
            // or switches — a chat simply left open was never written at all,
            // which is why roam transcripts looked uncached after a restart.
            io { core.flushCaches() }
            // Hold the process only while there is WORK to lose: a turn on the wire, or a
            // prompt already sent and still queued. An idle socket is not held — that was a
            // foreground-service notification for as long as the app was backgrounded.
            syncService()
        }
    }

    // --- the app's own auto reconnect ----------------------------------------
    // The core supervises reconnect while the PROCESS runs, so a socket that dies with the
    // app awake heals by itself. The case that does not is the phone in a pocket: Android
    // freezes us, the socket dies unobserved, and by the time we are thawed the core's
    // whole backoff budget is spent — leaving a dead wire and an app bar that said
    // "Offline · tap to reconnect". So the app keeps its own bounded schedule, fires it on
    // the terminal statuses (the core's give-up) and again on every foreground return, and
    // ALWAYS resumes the chat on screen (never a fresh session).
    private val MAIN_RETRY_KEY = "main"

    /** True while our reconnect loop is between attempts — the amber blink. */
    val autoRetrying = mutableStateOf(false)
    /** The attempts ran out; the dot is red until something else tries (a foreground
     *  return, an explicit connect, or the user opening an endpoint's page). */
    val linkFailed = mutableStateOf(false)

    private class RetryState {
        var attempt = 0
        var runnable: Runnable? = null
    }
    private val retries = HashMap<String, RetryState>()

    /** Stop [key]'s loop, wherever it is in the schedule. */
    private fun endRetry(key: String) {
        retries.remove(key)?.runnable?.let { main.removeCallbacks(it) }
    }

    /** Start [key]'s loop unless one is already running. Each tick calls [fire]; when the
     *  schedule is exhausted [giveUp] runs once and the loop is gone, so nothing keeps
     *  dialing in the dark. [fire] itself is the caller's guard — a tick that lands while
     *  the wire is already back should be a no-op, not a reason to stop the loop. */
    private fun beginRetry(key: String, fire: () -> Unit, giveUp: () -> Unit) {
        if (retries.containsKey(key)) return
        val st = RetryState()
        retries[key] = st

        fun tick() {
            if (!retries.containsKey(key)) return          // cancelled by a success
            if (st.attempt >= LINK_RETRY_DELAYS_MS.size) {
                retries.remove(key)
                giveUp()
                return
            }
            val delay = LINK_RETRY_DELAYS_MS[st.attempt++]
            val r = Runnable {
                st.runnable = null
                if (!retries.containsKey(key)) return@Runnable
                // A throw here would take the app down from a background retry, which is the
                // worst moment to crash: the user opens the phone to a dead app as well as a
                // dead wire. A failed attempt is just a failed attempt.
                runCatching { fire() }
                tick()
            }
            st.runnable = r
            main.postDelayed(r, delay)
        }
        tick()
    }

    /** The chat a reconnect must come back to: the MAIN chat on screen.
     *
     *  A roam-owned screen has NOTHING to resume here — the peer's own wire carries it, and
     *  naming a main chat instead would BIND it, which the core treats as displaying it: the
     *  transcript on screen would be replaced by that chat (measured 2026-11-22, "reopen the
     *  app and it opens the last non-roam chat"). The fallbacks that used to live here
     *  (`lastSessionId`, `store.lastSessionId`) were exactly that chat, chosen while a peer was
     *  on screen. Null now means "bring the wire up and bind nothing" — see `reconnectMain`. */
    private fun resumeTarget(): String? = resumeTargetFor(currentSession.value)

    /** Reconnect the main wire, resuming only a chat it actually owns.
     *
     *  Two shapes: the reader is in a MAIN chat (resume it, so its cache paints and the
     *  freshness rules apply), or the screen belongs to a peer / to no chat at all (attach —
     *  the wire for `session/list` and My Day, bound to nothing, so nothing is displayed). */
    private fun reconnectMain() {
        if (!permitted(AgentIntent.RECONNECT)) return
        val target = resumeTarget()
        if (target != null) open(resume = target) else open(attachOnly = true)
    }

    /** The main wire is down: start (or continue) the app's retry loop. Idempotent, and a
     *  no-op while a try is already in flight, the wire is up, or the budget is spent.
     *
     *  Sticky once it gives up: the LAST in-flight attempt of a spent loop can land an error
     *  after `giveUp()` has run, and letting that start a fresh loop would mean "red" was
     *  unreachable — the app would retry forever behind a dot that never admits it is stuck.
     *  A foreground return, a service restart or an explicit connect clears the flag. */
    private fun autoReconnectMain() {
        // A locked screen has no business dialing with the stored key — not on a foreground
        // return, a status drop, or a service restart. Unlock re-issues connectHome().
        if (!permitted(AgentIntent.RECONNECT)) return
        if (!store.hasKey()) return
        if (online.value || connecting) return
        if (linkFailed.value) return
        // Nothing on screen is a reason to attach, not a reason to stay dark: the wire also
        // carries `session/list`, projects and My Day.
        autoRetrying.value = true
        linkFailed.value = false
        beginRetry(
            key = MAIN_RETRY_KEY,
            fire = { if (!online.value && !connecting) reconnectMain() },
            giveUp = { autoRetrying.value = false; linkFailed.value = true },
        )
    }

    /** The START_STICKY restart path (see ConnectionService): the process was
     *  reclaimed with the service still holding it, and no Activity lifecycle
     *  will run — this is the only thing that brings the wires back. Same
     *  re-pokes the foreground return does, no-ops when already live. */
    fun rekindleOnServiceStart() {
        if (!permitted(AgentIntent.RECONNECT)) return
        main.post {
            linkFailed.value = false
            autoReconnectMain()
            redialFallenRoamPeers()
        }
    }

    /** Re-dial peers whose supervisor gave up (terminal error). An explicit
     *  user disconnect is recorded and respected. A foreground return is ONE fresh
     *  attempt per fallen peer — not an app-side retry loop: the core just spent
     *  its own budget, and a loop would overwrite the visible error with
     *  "connecting" indefinitely. */
    private fun redialFallenRoamPeers() {
        if (!permitted(AgentIntent.ROAM_CONNECT)) return
        for (peer in roamPeers.toList()) {
            val st = roamStatus[peer.name]
            if (st?.startsWith("error") == true && peer.name !in explicitRoamOff) {
                endRetry("roam:${peer.name}")
                connectRoam(peer.name)
            }
        }
    }

    // --- network changes, for the roam endpoint -------------------------------------
    // iroh cannot see Android's network changes from native code (its own docs for
    // `Endpoint::network_change`). Without being told, a Wi-Fi/cellular switch or a
    // background freeze left the roam endpoint on dead paths and a dead relay connection:
    // the link dropped, and every re-dial then waited out its 30 s dial timeout, so a peer
    // took minutes to come back after the app was reopened. The app is the one that can see
    // the change, so it reports every default-network change and every foreground return;
    // the core re-checks the endpoint and ends each peer's re-dial backoff.
    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) { main.post { nudgeRoam("network available") } }
        override fun onLost(network: Network) { main.post { nudgeRoam("network lost") } }
    }

    init {
        // Delivered on the system's connectivity thread (posted to main above); a frozen
        // process receives the queued callbacks when it thaws, which is exactly when the
        // endpoint needs them.
        runCatching {
            appContext.getSystemService(ConnectivityManager::class.java)
                ?.registerDefaultNetworkCallback(networkCallback)
        }.onFailure { noteApp("app: network callback not registered (${it.javaClass.simpleName})") }
    }

    /** Tell the core the network may have changed: it re-checks the roam endpoint and
     *  wakes every peer asleep between re-dials. Never dials a connected or explicitly
     *  disconnected peer. Silent while locked, like every other roam dial. */
    private fun nudgeRoam(reason: String) {
        if (roamPeers.isEmpty()) return
        if (!lockPermits(unlocked, AgentIntent.ROAM_CONNECT)) return
        noteApp("app: roam network nudge ($reason)")
        io { core.roamNetworkChanged() }
    }

    /**
     * Is there work in flight that a frozen process would lose?
     *
     * A turn is bound to THIS socket — goose cancels the run once its pongs stop — so a
     * backgrounded freeze mid-answer is a lost reply, not a pause. A queued prompt is a
     * message the user already sent. Those are the only two reasons to hold a foreground
     * service; an idle connection is not one (docs/NOTIFICATIONS.md).
     */
    private fun hasWorkToProtect(): Boolean =
        inFlight.isNotEmpty() || pendingSends.any { it.sessionId != null } ||
            hiddenWork.isNotEmpty()

    /**
     * The ONE rule for the foreground service, so no call site can leave it (and its
     * notification) up for a reason another site would disagree with.
     *
     * The hold is armed for the WHOLE duration of a turn, not only once the app goes to
     * the background (gh#121): a swipe from Recents while the chat is on screen removes
     * the task, and a process that had no foreground service is simply killed — the
     * socket closes and goose cancels the turn. Starting it at send (or at a live-run
     * adoption) means a Recents swipe finds a foreground service already protecting the
     * process. It is still released the moment the work stops (turn end, queue drain,
     * Stop): no idle hold, no permanent notification.
     */
    private fun syncService() {
        if (hasWorkToProtect()) {
            startService()
            return
        }
        serviceStartAttempts = 0
        main.removeCallbacks(serviceRetry)
        stopService()
    }

    /** Whether the app is currently in the foreground (for push dedup). */
    val isForeground: Boolean get() = appForeground

    private fun startService() {
        if (serviceRunning) return
        serviceRunning = true
        runCatching { appContext.startForegroundService(Intent(appContext, ConnectionService::class.java)) }
            .onSuccess { serviceStartAttempts = 0 }
            .onFailure {
                // A refusal must never crash the app, and it must not silently abandon the
                // hold either: the usual cause is the edge of the visible→background window
                // (setForeground(false) runs from a delayed onStop), while the turn's own
                // traffic is still arriving. Re-arm a couple of times; a POLICY refusal is
                // simply refused again, so the attempts are bounded.
                serviceRunning = false
                val exhausted = serviceStartAttempts >= SERVICE_START_RETRIES
                noteApp("app: foreground service refused (${it.javaClass.simpleName})" +
                    if (exhausted) " — giving up" else " — retrying")
                if (!exhausted) {
                    serviceStartAttempts++
                    main.removeCallbacks(serviceRetry)
                    main.postDelayed(serviceRetry, SERVICE_START_RETRY_MS)
                }
            }
    }

    private fun stopService() {
        if (!serviceRunning) return
        serviceRunning = false
        appContext.stopService(Intent(appContext, ConnectionService::class.java))
    }

    private fun lastAssistantText(): String =
        messages.lastOrNull { it.role == "assistant" }?.text ?: "Turn finished."

    /** Record the turn this app just announced (see the live path in onCoreRunEnded).
     *  The run id travels with it so a push for that SAME turn is deduped by run,
     *  not by a short same-session burst — a genuine second turn in one chat must
     *  still be announced. */
    fun noteAnnouncedTurn(sessionId: String?, runId: String? = null) {
        announcedTurnSession = sessionId
        announcedTurnAtMs = android.os.SystemClock.elapsedRealtime()
        announcedRunId = runId?.takeIf { it.isNotBlank() }
    }

    /** (session, seconds ago) of the last turn this app announced, or (null, null). */
    val announcedTurn: Pair<String?, Int?>
        get() {
            val session = announcedTurnSession ?: return null to null
            val secs = ((android.os.SystemClock.elapsedRealtime() - announcedTurnAtMs) / 1000).toInt()
            return session to secs
        }

    /** Run id of that last announced turn, when the end event carried one. */
    val announcedTurnRunId: String? get() = announcedRunId

    /** Every session id this device can legitimately name, for the push-target gate.
     *  Called from PushService's binder thread: this reads snapshot state and
     *  SharedPreferences only — no main-looper post, no intent, no lock gate to
     *  trip. The drawer list is a hint (paged, filtered, chatless sessions are
     *  omitted), so the cached ids matter: a genuine turn in the assistant thread
     *  must not be dropped just because no list ever returned it. */
    fun knownPushSessionIds(): Set<String> = buildSet {
        sessions.value.forEach { add(it.sessionId) }
        currentSession.value?.let { add(it) }
        store.assistantSessionId?.let { add(it) }
        store.lastSessionId?.let { add(it) }
        store.pendingPushSessionId?.let { add(it) }
    }.filter { it.isNotBlank() }.toSet()

    /** Stop the running turn. The core sends the ACP cancel; the server ends the turn and the
     *  queue drains on RunEnded. Stop means stop -- for THIS chat's queued prompts, which are
     *  dropped rather than deferred. A parked prompt in another chat is a different turn's
     *  business and survives. */
    fun cancel() {
        if (voiceState.value != VoiceState.IDLE) stopVoice("stop")
        cancelCoreTurn()
    }

    /** Cancel the ACP turn without changing conversation mode (used by barge-in). */
    private fun cancelCoreTurn() {
        core.cancel()
        // Barge-in reaches here with the mic still open: never release the voice
        // owner along with the turn owners. A full Stop has already left voice
        // through stopVoice(), so the protected kind is absent then.
        wake.releaseExceptKind("voice", "stop", immediate = true)
        main.removeCallbacks(thinkingFiller)
        speaker.stop()   // Stop means stop — spoken replies included
        currentSession.value?.let { sid ->
            inFlight.remove(sid)
            activeRunIds.remove(sid)
        }
        busy.value = false
        turnInFlight = false   // wire is free again; without this the queue never drains
        turnInFlightSession = null
        clearQueueFor(currentSession.value)   // Stop means stop: nothing queued here fires after
    }

    // --- Conversation mode -----------------------------------------------------
    //
    // One tap arms it; from then on the loop owns the turn: the mic stays open, a
    // local VAD cuts your speech into utterances on trailing silence, each one is
    // transcribed through goose's dictation and sent as a prompt, the reply is
    // spoken, and the mic is already listening again. Talking over the reply stops
    // it (barge-in) and starts a new utterance.

    private fun microphoneGranted(): Boolean =
        appContext.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun voiceAllowed(): Boolean = voicePermits(unlocked, appForeground, microphoneGranted())

    /** Dictation is an unstable Goose call on the session that owns the microphone.
     *  There is no safe Main fallback for a missing or different active session. */
    val dictationSupported: Boolean
        get() = dictationSession() != null

    private fun dictationSession(): String? {
        val sid = currentSession.value ?: return null
        if (!gooseSupported(sid) || core.activeSessionId() != sid) return null
        return sid
    }

    /** Bump the spoken-audio epoch. All voice state lives on `main`; this method
     *  is called only from main-posted lambdas or direct UI callbacks. */
    private fun nextVoiceGeneration(): Long {
        voiceGeneration += 1
        main.removeCallbacks(thinkingFiller)
        speaker.stop()
        replyStarted = false
        return voiceGeneration
    }

    private fun clearVoiceRequest() {
        voiceRequestId = null
        voiceRequestSession = null
        voiceTimeout?.let { main.removeCallbacks(it) }
        voiceTimeout = null
    }

    private fun acquireVoiceWake(generation: Long) {
        val session = currentSession.value ?: "<voice>"
        val owner = wakeOwnerKey("voice", session, generation.toString())
        voiceWakeOwner = owner
        wake.acquire(session, "voice", generation.toString())
    }

    private fun releaseVoiceWake(reason: String) {
        voiceWakeOwner?.let { wake.release(it, "voice-$reason", immediate = true) }
        voiceWakeOwner = null
    }

    /** A chat switch invalidates any speech already queued for the old chat, but
     *  conversation mode itself keeps listening in the new one. */
    private fun voiceChatChanged() {
        if (voiceState.value == VoiceState.IDLE) return
        clearVoiceRequest()
        releaseVoiceWake("chat")
        val generation = nextVoiceGeneration()
        acquireVoiceWake(generation)
    }

    /** One cleanup path for every reason conversation mode can end. No core call:
     *  stopping the mic is local; an ACP turn still running is stopped separately. */
    private fun stopVoice(reason: String) {
        if (voiceLoop == null && voiceState.value == VoiceState.IDLE && voiceNotice.value == null)
            return
        clearVoiceRequest()
        voiceLoop?.stop()
        voiceLoop = null
        nextVoiceGeneration()
        releaseVoiceWake(reason)
        voiceState.value = VoiceState.IDLE
        voiceLevel.value = 0f
        voiceNoticeFor(reason)?.let { voiceNotice.value = it }
    }

    /** MainActivity's mic-permission launcher reports denial here. */
    fun voicePermissionDenied() { main.post { stopVoice("permission-denied") } }

    /** The mic button: one tap in, one tap out. */
    fun toggleConversation() {
        if (voiceState.value == VoiceState.IDLE) startConversation() else stopConversation()
    }

    fun startConversation() {
        if (voiceLoop != null) return
        if (dictationSession() == null) {
            voiceNotice.value = "Dictation is not available on this endpoint"
            return
        }
        if (!voiceAllowed()) {
            voiceNotice.value = voiceNoticeFor(if (microphoneGranted()) "gated" else "permission-denied")
            return
        }
        val generation = nextVoiceGeneration()
        voiceNotice.value = null
        val loop = VoiceLoop(
            onUtterance = { wav -> onVoiceUtterance(wav) },
            onLevel = { lvl -> main.post { voiceLevel.value = lvl } },
            onBargeIn = { main.post { onVoiceBargeIn() } },
            isSpeaking = { speaker.speaking },
        )
        if (!loop.start()) {
            voiceNotice.value = voiceNoticeFor("microphone")
            return
        }
        voiceLoop = loop
        voiceState.value = VoiceState.LISTENING
        // Bounded: the wake lock has a 10-minute per-acquire cap and renews only
        // while this owner exists. It is released on every stop reason below.
        acquireVoiceWake(generation)
    }

    fun stopConversation() { stopVoice("stop") }

    /** A VAD-cut utterance: transcribe it. The text returns on `onTranscript`. */
    private fun onVoiceUtterance(wav: ByteArray) {
        if (voiceState.value == VoiceState.IDLE || !voiceAllowed()) return
        val sid = dictationSession()
        if (sid == null) {
            voiceNotice.value = "Dictation is not available on this endpoint"
            stopVoice("unsupported")
            return
        }
        // One pending request only. The core's callback cannot carry an id yet, so
        // a retake supersedes the older request rather than accepting its late reply.
        clearVoiceRequest()
        val request = UUID.randomUUID().toString()
        val observed = voiceGeneration
        voiceRequestId = request
        voiceRequestSession = sid
        voiceState.value = VoiceState.TRANSCRIBING
        val b64 = android.util.Base64.encodeToString(wav, android.util.Base64.NO_WRAP)
        // A wedged server must not leave the loop stuck out of listening. The
        // captured id/generation make an old timer harmless after a retake or Stop.
        val timeout = Runnable {
            if (!voiceRequestAccepts(voiceRequestId, request)) return@Runnable
            if (!voiceGenerationCurrent(voiceGeneration, observed)) return@Runnable
            voiceRequestId = null
            voiceRequestSession = null
            voiceTimeout = null
            voiceNotice.value = voiceNoticeFor("timeout")
            voiceState.value = VoiceState.LISTENING
        }
        voiceTimeout = timeout
        main.postDelayed(timeout, 20_000)
        io {
            // The session can change while audio is being encoded or the intents queue
            // is busy. Never let dictation fall through to Main in that case.
            if (!gooseSupported(sid) || core.activeSessionId() != sid) {
                main.post {
                    if (voiceRequestAccepts(voiceRequestId, request) &&
                        voiceGenerationCurrent(voiceGeneration, observed)) {
                        clearVoiceRequest()
                        voiceNotice.value = "Dictation is not available on this endpoint"
                        voiceState.value = VoiceState.LISTENING
                    }
                }
                return@io
            }
            unstable.dictationTranscribe(b64, "audio/wav", store.dictationProvider)
        }
    }

    /** A dictation transcript landed: send it as a prompt, exactly as if it were typed —
     *  including the local echo, which is the ONLY way the utterance reaches the chat (the
     *  live wire carries no user_message_chunk; it appears only in the next session/load
     *  replay), and the same queue/steer rules a typed message gets. */
    fun onVoiceTranscript(text: String, requestId: String? = null) {
        if (voiceState.value == VoiceState.IDLE) return   // mode was switched off mid-flight
        if (!voiceRequestAccepts(voiceRequestId, requestId)) return
        val targetSession = voiceRequestSession
        clearVoiceRequest()
        val t = text.trim()
        if (t.isEmpty()) {
            voiceNotice.value = voiceNoticeFor("empty")
            voiceState.value = VoiceState.LISTENING
            return
        }
        voiceNotice.value = null
        voiceState.value = VoiceState.LISTENING   // the mic is open while the model thinks
        sendWhenReady(t, targetSession)
    }

    /** The user spoke over the reply: stop the audio and abort the turn, but keep
     *  listening — barge-in must not exit conversation mode. */
    private fun onVoiceBargeIn() {
        clearVoiceRequest()
        nextVoiceGeneration()
        if (busy.value) cancelCoreTurn()
        if (voiceState.value == VoiceState.SPEAKING) voiceState.value = VoiceState.LISTENING
    }

    /** Ask goose which dictation providers are configured (backs an eventual STT picker). */
    fun refreshDictation() {
        val sid = dictationSession() ?: return
        io {
            if (gooseSupported(sid) && core.activeSessionId() == sid) unstable.dictationConfig()
        }
    }

    /** Compact the conversation history to reclaim context (goose /compact command). */
    fun compact() {
        if (!permitted(AgentIntent.SEND)) return
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        busy.value = true
        compactingSessions.start(sid)
        compacting.value = true   // client-initiated: don't wait for the server's own status echo
        compactionStatus.value = "Compacting…"
        sendPromptBlocks("/compact", emptyList(), expect = sid)
    }

    /** Is a live wire carrying the chat on screen? The main connection's `online` is the
     *  wrong question for a peer-owned chat, which rides its own iroh connection. */
    val wireUpForCurrentChat: Boolean
        get() {
            val peer = currentRoamPeer
            return if (peer != null) roamStatus[peer] == "ready" else online.value
        }

    /**
     * The wire that owns the in-flight turn is gone for good, so nothing this app can
     * receive will ever end that turn: the peer's RunEnded died with the connection, and a
     * host that was killed emits neither it nor an empty run id. Left armed, `busy` stays
     * true forever — the composer keeps saying "Queue message…", every later send is parked
     * behind a turn that can never finish, and NOTHING surfaces a failure. On 2026-09-16 the
     * user's "stop" messages sat in the client for an hour exactly that way.
     *
     * The transcript and the queue are kept: queued bubbles stay on screen and flush on the
     * next Ready. If a turn really is still running server-side, the peer's next live-run
     * update re-adopts `busy` (see [onCoreActiveRun]).
     *
     * Only the wire that OWNS the turn may release it — a drop in another chat, or on the
     * main socket while a peer owns the turn, must not.
     */
    private fun releaseTurnForLostWire(lostSessionId: String) {
        noteApp("app: lost-wire $lostSessionId wake=${wake.snapshot()}")
        // Release this chat's CPU hold even if it is not the UI-owned turn: a
        // roam peer can stream in the background. The bounded grace lets the
        // reconnect land before we let the phone sleep again.
        wake.releaseSession(lostSessionId, "lost-wire")
        if (!turnOwnerMatches(turnInFlightSession, currentSession.value, lostSessionId)) return
        // Drop the id from the per-chat set too. Leaving it there made a switch away
        // and back RE-DERIVE turnInFlight from inFlight in resetTurnRouting, so the
        // dead turn's spinner came back with no wire left to end it.
        val lostRunId = activeRunIds[lostSessionId]
        inFlight.remove(lostSessionId)
        activeRunIds.remove(lostSessionId)
        if (lostRunId != null && lostRunId == activeRunId) {
            activeRunId = null
            activeRunIdState.value = null
        }
        busy.value = false
        turnInFlight = false
        turnInFlightSession = null
        // Nothing will ever append to that bubble again, so its plain-text pass is over.
        streamingRowId.value = null
    }

    /** Answer the given approval request; null optionId denies (cancelled). */
    fun answerPermission(p: AcpEvent.Permission, optionId: String?) =
        answerPermission(p.toolCallId, optionId)

    /** The core's new responder API takes the REQUEST ID first; it is what selects the
     *  parked wire-level responder (main or a specific roam peer). Removing by the same id
     *  keeps the sheet queue in step with the core's own registry. */
    fun answerPermission(requestId: String, optionId: String?) {
        if (!permitted(AgentIntent.ANSWER_PERMISSION)) return
        if (requestId.isBlank()) return
        core.respondPermission(requestId,
            if (optionId != null) PermissionOutcome.Selected(optionId) else PermissionOutcome.Cancelled)
        permissions.takeRequest(requestId)
    }

    // ---------------------------------------------------------------------------
    // Core event translation (all handlers run on the main thread)
    // ---------------------------------------------------------------------------

    private fun onCoreStatus(st: ConnectionStatus) {
        noteApp("app: status=$st live=$live online=${online.value} wake=${wake.snapshot()}")
        mirrorCoreLog()
        if (st is ConnectionStatus.Alert) {
            // Advisory (failed control RPC, e.g. a roam provider pick the peer
            // refused): the connection is fine, so it must NOT land in the
            // status line the offline dot reads — a toast is the whole surface.
            android.widget.Toast.makeText(appContext, st.message, android.widget.Toast.LENGTH_LONG).show()
            return
        }
        when (st) {
            // Unreachable (the if above returns first) — keeps the sealed when
            // exhaustive so the compiler still flags any NEW status variant.
            is ConnectionStatus.Alert -> return
            ConnectionStatus.Ready -> onCoreReady()
            ConnectionStatus.Connecting -> {
                connecting = true
                status.value = "connecting…"
            }
            ConnectionStatus.Syncing -> {
                // A resync replay (the server changed the active session — another
                // client, or auto-compaction): the core clears and re-streams the
                // transcript in place, exactly like an open. Mark it active so the
                // transcript pins to the bottom while it rebuilds and snaps on the
                // Ready that follows (replayDoneTick), instead of replaying the
                // whole chat while the list sits wherever it was.
                replayActive.value = true
                replayProgress.value = 0
                status.value = "loading session…"
            }
            ConnectionStatus.Disconnected -> {
                live = false; connecting = false; online.value = false
                capabilitiesByEndpoint.remove("")
                replayActive.value = false
                if (currentRoamPeer == null) endOpenWait()
                status.value = "not connected"
                if (voiceState.value != VoiceState.IDLE) stopVoice("wire-lost")
                // The turn may belong to a chat the reader already switched away from;
                // the recorded owner wins over the screen (both are main-wire ids here).
                if (currentRoamPeer == null) {
                    (turnInFlightSession ?: currentSession.value)
                        ?.takeIf { peerOf(it) == null }?.let { releaseTurnForLostWire(it) }
                }
                // A drop is not the user's cue to act any more: retry it, bounded, resuming
                // the chat on screen. (Explicit disconnects don't exist on the main wire —
                // there is no intent for one — so every drop here is fair game.)
                autoReconnectMain()
            }
            is ConnectionStatus.Error -> {
                live = false; connecting = false; online.value = false
                capabilitiesByEndpoint.remove("")
                replayActive.value = false
                if (currentRoamPeer == null) endOpenWait()
                status.value = friendlyConnectError(st.message)
                if (voiceState.value != VoiceState.IDLE) stopVoice("wire-lost")
                if (currentRoamPeer == null) {
                    (turnInFlightSession ?: currentSession.value)
                        ?.takeIf { peerOf(it) == null }?.let { releaseTurnForLostWire(it) }
                }
                // A refusal (bad key, untrusted cert) is not worth a retry schedule — the
                // dot goes straight to red so the connection settings are one tap away.
                if (linkFailureIsTerminal(st.message)) {
                    endRetry(MAIN_RETRY_KEY)
                    autoRetrying.value = false
                    linkFailed.value = true
                } else autoReconnectMain()
            }
        }
    }

    private fun friendlyConnectError(msg: String): String {
        // The core's message is raw SDK text ("internal error at …: WebSocket connect
        // failed: …"). A timeout to the wrong port is the #1 login failure, so when we
        // know what we tried, say so — and what the empty-port default actually is.
        if (!msg.contains("WebSocket connect failed")) return msg
        val target = lastConfig?.let { "${it.host}:${it.port}" } ?: return msg
        return when {
            msg.contains("timed out") ->
                "can't reach $target — timed out. Empty port = 443 (wss); goose.gauvin.id only listens on 443."
            msg.contains("refused") ->
                "can't reach $target — refused. Is the server running?"
            else -> "can't reach $target — ${msg.substringAfterLast(": ")}"
        }
    }

    private fun onCoreReady() {
        live = true; connecting = false; online.value = true
        // Ready is the main wire's handshake, even when the displayed chat belongs
        // to a Roam peer. Snapshot the main endpoint explicitly, not the shown chat.
        refreshEndpointCapabilitiesForEndpoint("")
        // The wire is back: the auto-reconnect loop has nothing left to do, and the dot
        // goes green. Also covers a reconnect that succeeded while our schedule was
        // still ticking.
        endRetry(MAIN_RETRY_KEY)
        autoRetrying.value = false
        linkFailed.value = false
        // A Ready that lands after the screen locked must not bind/adopt a session, consume a
        // deferred open, send /clear, or drain a parked prompt (all below). The wire's status
        // stays accurate; the drawer can still read its session list behind the lock screen.
        if (!permitted(AgentIntent.OPEN_SESSION)) {
            refreshSidebar()
            return
        }
        // A UnifiedPush registration can win the race with the first Main handshake.
        // Publish the stored token now that Main's capabilities are known; unsupported
        // Main endpoints never reach this call.
        if (mainCapabilities?.gooseSupport == true && store.pushEnabled && store.pushEndpoint.isNotBlank())
            publishPushEndpoint(store.pushEndpoint)
        // Consume a deferred open BEFORE the active-session check: a first connect whose
        // `connectResume` failed (or a transient session that never bound) reaches Ready
        // with no active id, and returning first would drop the tap the user made while
        // connecting — leaving the blank chat it was meant to replace (grouse#19).
        val deferred = pendingResumeAfterConnect
        if (deferred != null) {
            pendingResumeAfterConnect = null
            // The user may have switched to a peer (or to a different main chat) while
            // the connect was in flight. A deferred open BINDS, and binding DISPLAYS:
            // consuming it now would repaint the peer screen with a main transcript.
            if (currentRoamPeer == null && peerOf(currentSession.value) == null &&
                currentSession.value == deferred) {
                if (pendingRecipeId != null) core.newSessionWithMode(
                    pendingRecipeId.also { pendingRecipeId = null },
                    pendingProjectId.also { pendingProjectId = null },
                    pendingMode.also { pendingMode = null })
                else core.openSession(deferred)
                return
            }
            noteApp("app: dropped deferred open $deferred (peer=$currentRoamPeer shown=${currentSession.value})")
        }
        if (pendingNewSessionAfterConnect) {
            pendingNewSessionAfterConnect = false
            val rid = pendingRecipeId.also { pendingRecipeId = null }
            core.newSessionWithMode(rid, pendingProjectId.also { pendingProjectId = null },
                pendingMode.also { pendingMode = null })
            return
        }
        val sid = core.activeSessionId()
        // No session on this wire: an ATTACH (`connectHome`, and every reconnect whose screen
        // belongs to a peer or to no chat). Nothing to adopt — the whole point — but the wire
        // is live, so the lists behind the landing page, the drawer and My Day are readable
        // again. Without this a reconnect on a peer's chat left the drawer stale for the rest
        // of the process, because the only other refresh lives in the adoption block below.
        if (sid == null) {
            refreshSidebar()
            return
        }
        // A launch connects but opens nothing: the resumed session belongs to no screen, and
        // adopting it here is what made an app opened on the landing page quietly swap a
        // conversation in behind the reader. Cleared on the first Ready, so a later reconnect
        // (or the next explicit open) adopts as usual.
        if (launchQuiet) {
            launchQuiet = false
            noteApp("app: launch connected; not adopting $sid")
            // Nothing is on screen, but the landing page lists recent chats — and the only
            // other place that fetches them is the adoption block below, which this returns
            // before. Without it a launch showed an empty landing page over a live wire.
            refreshSidebar()
            return
        }
        // Latest tap wins: a Ready for a session the user already navigated away from
        // (a superseded load, or the transient session a cold connect binds) must not
        // stand. Re-open what is on screen once instead of adopting the stale id —
        // then the normal Ready for THAT load adopts it. A load that genuinely cannot
        // succeed reports via onCoreSessionOpenFailed, and the one-attempt guard keeps
        // us from looping on it (grouse#19).
        val shown = currentSession.value
        if (currentRoamPeer == null && shown != null && shown != sid) {
            if (reopenAttemptedFor != shown) {
                reopenAttemptedFor = shown
                core.openSession(shown)
            }
            return
        }
        // A roam peer owns the chat: Ready here is the MAIN connection's — don't repoint the
        // on-screen session at it. AND: if the user is already explicitly looking at a
        // different Main chat (currentSession set to another id), a late/other Ready must
        // not steal the screen — that was the "opened a different chat, showing the wrong
        // conversation" cold-start race. Adopt the wire's session only when nothing else is
        // shown (cold start) or it already matches what's on screen (reconnect resume).
        if (currentRoamPeer == null && (currentSession.value == null || currentSession.value == sid)) {
            reopenAttemptedFor = null
            lastSessionId = sid
            store.lastSessionId = sid
            if (currentSession.value != sid) resetContextUsage()   // cold start: nothing to carry
            currentSession.value = sid
            // (A chat started from inside a project is filed by session/new's
            // `_meta.projectId` now — grouse#5 P0 — not a post-Ready call.)
            pendingClearOnReady?.let { target ->
                pendingClearOnReady = null
                if (target == sid && gooseSupported(sid)) {
                    discardRepaint()
                    messages.clear()          // the replay we just took is about to be void
                    core.sendPrompt(Prompt(listOf(PromptBlock.Text("/clear"))), SendExpect(sid))
                }
            }
            if (pendingAssistantRename) {
                pendingAssistantRename = false
                core.renameSession(sid, ASSISTANT_TITLE)
                store.assistantSessionId = sid
            }
            // Populate the in-chat "N tools" indicator and the per-extension tool lists.
            // MCP-backed extensions come up asynchronously AFTER the session is ready: a
            // tools/list fired here returns only the builtins (measured). Ask again shortly
            // for the full picture rather than caching a half-built one. (Peer-owned sessions
            // are skipped: the unstable surface routes to the main connection only.)
            detachedPeerExts.value = emptyList()
            sessionCatalog.value = emptyList()   // the previous chat's rows must not linger
            sessionCatalogFor.value = null
            if (gooseSupported(sid)) io { unstable.listTools(sid) }
            main.postDelayed({
                if (live && core.activeSessionId() == sid && gooseSupported(sid)) io { unstable.listTools(sid) }
            }, 2500)
            if (gooseSupported(sid)) io { unstable.sessionExtensionsList(sid) }
            // A pin persisted from a previous run has no transcript row to fetch its template
            // (a replay does not re-hydrate mcpApp), so fetch it here — this is the first point
            // the core has an active session id for the unstable resources/read to route on.
            ensurePinnedLoaded()
            // Transcript MCP-App rows whose template fetch was skipped because the
            // paint landed before the wire rebinds: retry now the session is active.
            refetchAppTemplates()
            core.listSessions()   // so the Assistant thread can be resolved by title
        }
        // Global extension defaults and the provider inventory are Main-scoped RPCs.
        // A peer chat's session tools/catalog are refreshed above on its own owner; do
        // not use the peer's Goose capability as permission to call Main's globals.
        if (gooseSupported(null)) {
            io { unstable.listGlobalExtensions() }
            io { unstable.providersList() }
        }
        // A prompt typed before the chat bound (currentSession was null) has no session key.
        // Bind it to the session that just became ready so the drain below sends it instead
        // of leaving it in the queue forever.
        if (currentSession.value == sid) bindOrphanSends(sid)
        // Ready says the WIRE is live, not that this chat's open succeeded. The
        // loading bar is closed by onSessionOpened / onSessionOpenFailed (or a
        // typed replay-progress done) — never by a status inference here.
        // A queued prompt is not in the server history yet; the core echoes it
        // when it finally goes out, so the client must not add a row of its own
        // here (it would survive the echo and show the prompt twice).
        // Send ONE queued prompt; RunEnded drains the rest. Firing the whole
        // deque at once would interleave the prompts in the transcript and
        // misattribute each reply — the exact failure the queue exists to prevent.
        dequeueFor(sid)?.let { p ->
            store.pendingPushSessionId = sid
            turnInFlight = true
            turnInFlightSession = sid
            inFlight.add(sid)
            busy.value = true
            sendPromptBlocks(p.text, p.images, p.files, expect = sid)
        }
    }

    /** The unified list lives in the CORE (main + every roam peer). An older `.so`
     *  is the only reason to fall back to the event's main-only list; the drawer
     *  and recent list must not build their own peer merge. */
    private fun coreAllSessions(): List<SessionSummary>? = runCatching { core.allSessions() }.getOrNull()

    private fun publishSessions(all: List<SessionSummary>) {
        sessions.value = all.map { it.toInfo() }
    }

    private fun onCoreSessions(list: List<SessionSummary>) {
        val all = coreAllSessions()
        if (all != null) {
            publishSessions(all)
        } else {
            // Older core: keep the peer rows across a main refresh (the roam
            // merge was additive) rather than wiping them with a main-only list.
            val roam = this.sessions.value.filter { ownerFromId(it.sessionId).kind == OwnerKind.PEER }
            sessions.value = list.map { it.toInfo() } + roam
        }
        if (!gooseSupported(null)) return
        // Seed/heal through the single resolver: an id missing from the fresh list is
        // stale (the thread was replaced/archived on the server) and re-resolved.
        run {
            val cached = store.assistantSessionId
            if (cached == null || sessions.value.none { it.sessionId == cached })
                assistantSessionId()
        }
        if (pendingOpenAssistant) {
            pendingOpenAssistant = false
            val id = assistantSessionId()
            // If no assistant thread exists (e.g. an interrupted reset, or a fresh box),
            // recreate one instead of silently no-oping so openAssistant() can never dead-end.
            if (id != null) openSession(id, knownKind = SessionKind.ASSISTANT) else beginAssistantThread()
        }
    }

    /** Mirror the core's transcript into `messages`. Clear rebuilds from the core's snapshot
     *  (a fresh cached transcript arrives as Clear + nothing else; a live replay arrives as
     *  Clear + chunks). The app's bubbles are per-message ids allocated here; the core's
     *  message ids correlate Updates to the right bubble. */
    /** Core item id -> app bubble id (the LazyColumn key). Kept across a Reset of the
     *  SAME chat, so a repaint re-adds each row under the key it already had and the
     *  list neither redraws nor loses the reader's place; another chat's Reset clears it. */
    private val coreKeyToAppId = HashMap<String, Long>()
    /** The chat whose rows [coreKeyToAppId] maps (the last Reset's session). */
    private var keyMapOwner: String? = null
    /** The rows a chat showed when it was left, with the list keys they were shown under. */
    private class ShelvedChat(val rows: List<ChatMessage>, val keys: Map<String, Long>)
    /** The chats most recently left. Going back to one puts its rows on screen in the SAME
     *  main-thread message as the tap, under the SAME keys, so the list never shows empty and
     *  the core's paint that follows lands on rows that are already there: when nothing
     *  changed it replaces each row with an equal one and nothing on screen moves. Before
     *  this, every return cleared the list, waited for the core's 60 rows to cross the
     *  thread boundary, and rebuilt every row under a new key. Least recently used first. */
    private val shelf = object : LinkedHashMap<String, ShelvedChat>(8, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ShelvedChat>?): Boolean =
            size > SHELF_CHATS
    }

    /** Keep the rows on screen for a later return to this chat. Only rows the core painted
     *  for the chat being shown, and never a repaint that is half applied. */
    private fun shelveShownChat(next: String?) {
        val shown = currentSession.value ?: return
        if (shown == next || shown != keyMapOwner || repaintRows != null || messages.isEmpty()) return
        shelf[shown] = ShelvedChat(messages.toList(), HashMap(coreKeyToAppId))
    }

    /** Put a shelved chat's rows back, with its keys, ahead of the core's own paint. */
    private fun unshelve(sessionId: String) {
        val kept = shelf[sessionId] ?: return
        coreKeyToAppId.clear()
        coreKeyToAppId.putAll(kept.keys)
        keyMapOwner = sessionId
        messages.addAll(kept.rows)
        noteApp("app: openSession $sessionId shown from memory (${kept.rows.size} rows)")
    }
    /** A repaint's rows, collected from its Reset to its Window and applied in ONE main
     *  message, so no frame ever shows the cleared list between them. Null when no
     *  repaint is open. */
    private var repaintRows: MutableList<Pair<String, ChatMessage>>? = null
    private val repaintFlush = Runnable { flushRepaint() }

    private fun flushRepaint() {
        val rows = repaintRows ?: return
        repaintRows = null
        main.removeCallbacks(repaintFlush)
        messages.clear()
        rows.forEach { (key, bubble) -> upsertBubble(key, bubble) }
    }

    private fun discardRepaint() {
        repaintRows = null
        main.removeCallbacks(repaintFlush)
    }
    /** Older items collected during a loadOlder, prepended as one batch on Window. */
    private val olderPending = mutableListOf<Pair<String, ChatMessage>>()
    private var loadingOlder = false
    /**
     * Server-shared files being downloaded, keyed by OWNER + server path. A path is
     * only unique on one peer/session: two peers can share a relative path, so a
     * path-only key showed one chat's card the other chat's progress. Absent means
     * idle — a reopened chat starts empty on purpose, because the core's cache is
     * the record: the first tap reports `saved` without a round trip.
     */
    val fileDownloads = androidx.compose.runtime.mutableStateMapOf<String, FileDownload>()

    /** The CORE's ownership answer, with the id namespace as a fallback for an older
     *  build. Every ROUTING decision goes through here: the `roam:` prefix is only a
     *  client-side display namespace, and a peer session can be named without it. */
    private fun ownerOf(sessionId: String?): OwnerView {
        if (sessionId.isNullOrBlank()) return OwnerView(OwnerKind.MAIN, null)
        val coreOwner = runCatching { core.sessionOwner(sessionId) }.getOrNull()
        if (coreOwner != null) {
            val view = classifyOwner(coreOwner.kind.toString(), coreOwner.label)
            // A roam kind whose binding carries no nickname still needs a routing label;
            // recover it from the display id rather than treating the session as local.
            if (view.kind == OwnerKind.PEER && view.peer == null) {
                ownerFromId(sessionId).peer?.let { return OwnerView(OwnerKind.PEER, it) }
            }
            return view
        }
        return ownerFromId(sessionId)
    }

    /** Peer nickname when the CORE says this session lives on a peer, else null. */
    private fun peerOf(sessionId: String?): String? = ownerOf(sessionId).peer

    /** The full download key: peer namespace + display session id + server path. */
    private fun fileKey(sessionId: String?, path: String): String =
        fileKeyFor(peerOf(sessionId), sessionId, path)

    /** A file event may name a peer's raw id; normalize it to the display id the
     *  transcript row uses so the lookup key matches the row's key. */
    private fun fileEventSessionId(sessionId: String): String {
        val shown = currentSession.value
        return if (shown != null && shown.startsWith("roam:") && sessionId == shown.substringAfter(':'))
            shown else sessionId
    }

    /** UI lookup for a row in the CURRENT chat (which own the row's file). */
    fun fileDownload(file: AttachedFile): FileDownload? =
        currentSession.value?.let { fileDownloads[fileKey(it, file.path)] }

    /** Fallback only: older core builds emit `FileEvent` without a session id, so
     *  remember who asked, in fetch order. New events carry it and skip this map. */
    private val fileFetchOwners = java.util.concurrent.ConcurrentHashMap<String, ArrayDeque<String>>()

    private fun noteFileFetch(sessionId: String, path: String): String {
        val key = fileKey(sessionId, path)
        synchronized(fileFetchOwners) {
            fileFetchOwners.getOrPut(path) { ArrayDeque() }.addLast(key)
        }
        return key
    }

    private fun peekFileOwner(path: String): String? = synchronized(fileFetchOwners) {
        fileFetchOwners[path]?.firstOrNull()
    }

    private fun finishFileOwner(path: String) {
        synchronized(fileFetchOwners) {
            val queue = fileFetchOwners[path] ?: return@synchronized
            queue.removeFirst()
            if (queue.isEmpty()) fileFetchOwners.remove(path)
        }
    }

    /** Fetch a shared file (an `ItemKind.FILE` row) into this device's cache. The
     *  optional session id is the row's owner, not whatever chat happens to be displayed;
     *  the artifacts dialog uses it for background rows. Goose's attachment reader is an
     *  unstable/Grouse feature, so check that exact endpoint before starting the fetch. */
    fun fetchFile(file: AttachedFile, sessionId: String? = null) {
        val sid = sessionId ?: currentSession.value ?: return
        if (file.path.isEmpty() || !gooseSupported(sid)) return
        val key = noteFileFetch(sid, file.path)
        fileDownloads[key] = FileDownload("downloading", 0, file.bytes.coerceAtLeast(0), "", "")
        core.fetchFile(sid, file.path, file.name, file.mime, file.sha256)
    }

    /** True while the core can still emit items older than the painted window. */
    val itemHasOlder = mutableStateOf(false)
    /** True while the visible rows are a disk-cache paint awaiting settlement. */
    val itemCached = mutableStateOf(false)
    /** True while a scroll-back is waiting on the core — which, past what this device
     *  has already fetched, is a round trip to the server (the core pages the wire;
     *  docs/TRANSCRIPT_MODEL.md "Windows"). Drives the row at the top of the list. */
    val loadingOlderItems = mutableStateOf(false)

    /** The page this client is waiting on. A Window always ends the wait; if one never
     *  comes (a wire dropped mid-page, a peer that answers nothing) a stuck flag is not
     *  just a stale spinner: `onCoreItem` PARKS every later row while a page is in
     *  flight, so the chat silently stops updating and `loadOlder` dead-ends on its own
     *  guard — the exact "the latest messages are not displayed" shape, with nothing on
     *  screen to explain it. Bound it, and flush what it was holding. */
    private val olderWatchdog = Runnable {
        if (loadingOlder) {
            olderPending.forEach { (key, bubble) -> upsertBubble(key, bubble) }
            olderPending.clear()
            setLoadingOlder(false)
            // `itemHasOlder` is left alone: the core still believes there is
            // history, and a later scroll-back retries the page. Only the GATE
            // is released, so the transcript keeps updating either way.
            noteApp("app: no answer to loadOlder in 10s — flushed the page gate")
        }
    }

    private fun setLoadingOlder(loading: Boolean) {
        main.removeCallbacks(olderWatchdog)
        if (loading) main.postDelayed(olderWatchdog, 10_000)
        loadingOlder = loading
        loadingOlderItems.value = loading
    }

    private fun appIdFor(coreId: String): Long =
        coreKeyToAppId.getOrPut(coreId) { chatMessageSeq.getAndIncrement() }

    private fun rowIndexOf(coreId: String): Int {
        val appId = coreKeyToAppId[coreId] ?: return -1
        return messages.indexOfFirst { it.id == appId }
    }

    private fun onCoreItem(op: TranscriptOp, owner: String?) {
        // The core's display gate can still name the chat we just left when an op is
        // emitted, and by the time this main-looper lambda runs the screen may already
        // show the new chat (or vice versa). Never paint a stale owner's rows into the
        // new chat's bubble map. Unknown owner (no Reset yet in this process) is allowed.
        val shown = currentSession.value
        if (owner != null && shown != null && owner != shown) {
            noteApp("app: dropped ${op.javaClass.simpleName} owner=$owner shown=$shown")
            return
        }
        // Only rows and the closing Window belong to an open repaint; anything else
        // (a streamed chunk, a Remove) applies to the repainted list, so land it first.
        if (repaintRows != null && op !is TranscriptOp.Upsert &&
            op !is TranscriptOp.Window && op !is TranscriptOp.Reset) flushRepaint()
        // Live rows settle the cache paint. Upserts belonging to a repaint are
        // buffered until its Window, which carries the authoritative flag.
        if (op is TranscriptOp.AppendText || op is TranscriptOp.AppendOutput ||
            (op is TranscriptOp.Upsert && repaintRows == null)) {
            itemCached.value = false
        }
        when (op) {
            is TranscriptOp.Reset -> {
                noteCoreEvent()
                if (op.sessionId != keyMapOwner) coreKeyToAppId.clear()
                keyMapOwner = op.sessionId
                repaintRows = mutableListOf()
                main.removeCallbacks(repaintFlush)
                main.postDelayed(repaintFlush, REPAINT_FLUSH_MS)
                olderPending.clear()
                streamingRowId.value = null
                setLoadingOlder(false)
                // A Reset replaces rows; it does NOT answer the open. Only
                // onSessionOpened / onSessionOpenFailed may clear `openFailed`
                // or the loading bar (grouse#19 — a paint can arrive for a
                // different chat while the tapped one never loaded).
                replayProgress.value = 0
            }
            is TranscriptOp.Upsert -> {
                // A ToolGroup expands to one row per call: the chat UI groups
                // consecutive "tool" rows itself and each call keeps a stable
                // tool_call_id key.
                // A tool row is the only carrier of a sub-agent's progress (goose keeps
                // child sessions off ACP), so the Activity sheet re-reads its lanes here.
                val kind = op.item.kind
                if (kind == ItemKind.TOOL || kind == ItemKind.TOOL_GROUP) refreshActivity()
                val rows = itemRows(op.item)
                // Not every Upsert is progress: the step summarizer rewrites chip
                // labels while the turn runs, and the tool lifecycle repeats the
                // same row. Counting those kept a genuinely stuck turn reading
                // "quiet 0s", which is exactly the reading this readout exists to
                // give (see turnDiag).
                val progress = rows.any { (key, bubble) ->
                    val idx = rowIndexOf(key)
                    idx < 0 || messages[idx].let {
                        it.text != bubble.text || it.output != bubble.output ||
                            it.steps != bubble.steps || it.status != bubble.status ||
                            it.role != bubble.role
                    }
                }
                if (progress) noteCoreEvent()
                val repaint = repaintRows
                if (repaint != null) repaint.addAll(rows)
                else if (loadingOlder) olderPending.addAll(rows)
                else rows.forEach { (key, bubble) -> upsertBubble(key, bubble) }
                if (progress && replayActive.value) replayProgress.value++
            }
            is TranscriptOp.AppendText -> {
                noteCoreEvent()
                val idx = rowIndexOf(op.id)
                if (idx >= 0) {
                    messages[idx] = messages[idx].copy(text = messages[idx].text + op.chunk)
                    // This bubble is the one being written to, so it is the one that
                    // renders plain-text until the turn ends (see [streamingRowId]).
                    streamingRowId.value = messages[idx].id
                }
            }
            is TranscriptOp.AppendOutput -> {
                noteCoreEvent()
                val idx = rowIndexOf(op.id)
                if (idx >= 0) messages[idx] = messages[idx].let {
                    // Live output appends (capped); the finalizing Upsert replaces.
                    it.copy(output = (it.output + op.chunk).takeLast(4000))
                }
            }
            is TranscriptOp.Remove -> {
                val idx = rowIndexOf(op.id)
                if (idx >= 0) messages.removeAt(idx)
                coreKeyToAppId.remove(op.id)
            }
            is TranscriptOp.Window -> {
                flushRepaint()
                itemCached.value = op.cached
                // Rows on screen answer the tap's wait: the chat is showing. An empty sweep
                // (a reload's clear) is not a paint, so it leaves the wait running.
                if (messages.isNotEmpty()) endOpenWait()
                // The chat is painted, so its work lanes are settled too: this is where an
                // OPEN learns them (a delegate that finished before you opened the chat has
                // no live row to nudge the refresh, and the header badge would stay empty).
                refreshActivity()
                if (loadingOlder) {
                    // Older items arrive oldest-first; insert them as one batch.
                    olderPending.forEach { (key, bubble) -> upsertBubble(key, bubble) }
                    olderPending.clear()
                    setLoadingOlder(false)
                }
                // `clear()` emits a Reset AND a Window with nothing behind it — the
                // sweep a full reload starts with. That Window is not a cursor: taking
                // its `has_older = false` as the truth cancelled the drain the reload
                // had just armed, so the rebuilt chat stopped at the newest window
                // instead of walking its history back in. Only a Window over paint
                // says anything about where the store's origin is.
                val emptySweep = messages.isEmpty() && op.oldestId.isEmpty()
                if (!emptySweep) itemHasOlder.value = op.hasOlder
                if (drainingHistory && !emptySweep) {
                    if (op.hasOlder) loadOlder(HISTORY_DRAIN_BATCH) else drainingHistory = false
                }
                // A Window reports the PAINT, not the outcome of the open: leave
                // `replayActive`/`openFailed` to the core's typed open answer.
                // Replay progress may still be reported by onReplayProgress(done).
                replayProgress.value = 0
            }
        }
        // A steer's confirmation is its own text coming back as a user row (the core echoes
        // every prompt, steered or sent), so each transcript update is a chance to retire a
        // "steering…" card. `messages` is the chat on screen's rows, hence `shown`.
        confirmSteers(shown)
    }

    /** An open answer belongs to the chat on screen. Peers may report a raw session
     *  id while the drawer/transcript name it `roam:<peer>:<id>`; accept both, never
     *  a different chat's answer. */
    private fun isShownSession(sessionId: String): Boolean {
        val shown = currentSession.value ?: return false
        return sessionId == shown ||
            (shown.startsWith("roam:") && sessionId == shown.substringAfter(':'))
    }

    /** The core could not open the chat the user tapped and bound NOTHING in its
     *  place (grouse#19). Stop the spinner, keep the failed session on screen
     *  (its cache, if any), and record WHY so the chat can say it rather than
     *  looking like an empty conversation nobody asked for. */
    private fun onCoreSessionOpenFailed(sessionId: String, message: String) {
        // A thread chat the server has deleted must not be opened again: drop the
        // mapping so the next Discuss mints a fresh conversation instead of retrying
        // a dead id forever.
        // A dead thread link is dropped by the CORE (it owns the map): the open failure
        // is where a cached id is proven stale (grouse#19). Nothing to do here.
        // Same rule for the assistant thread: the cached id is authoritative, so its
        // failure is the ONLY signal that it is gone. Dropping the cache here means the
        // next tap re-resolves it by title — or mints the thread, which is correct once
        // the server has actually said this one does not exist.
        if (sessionId == store.assistantSessionId) store.assistantSessionId = null
        if (!isShownSession(sessionId)) return  // a background tap that lost the race
        replayActive.value = false
        replayProgress.value = 0
        endOpenWait()
        setLoadingOlder(false)
        olderPending.clear()
        val shown = currentSession.value
        val title = sessions.value.firstOrNull { it.sessionId == shown || it.sessionId == sessionId }?.title
        openFailed.value = "Couldn't open ${title?.takeIf { it.isNotBlank() } ?: "that chat"} — $message"
    }

    /** The positive open answer: only this event, never a Reset/Window/Ready, is
     *  allowed to say the tap succeeded. The failure event above is the only
     *  negative answer; between them the honest state is "still loading". A full
     *  replay keeps its own bar until `onReplayProgress(done)`.
     *
     *  It does NOT move the list. The chat was painted (and the reader's place
     *  restored) when its rows landed, often seconds before this answer; snapping
     *  here yanked a reader who had already started scrolling. */
    private fun onCoreSessionOpened(sessionId: String) {
        // Peers may report a raw id; use the displayed namespaced id when it is
        // the chat on screen so the snapshot is filed under the right endpoint.
        val routedSession = if (isShownSession(sessionId)) currentSession.value else sessionId
        refreshEndpointCapabilities(routedSession)
        mirrorCoreLog()
        if (!isShownSession(sessionId)) return
        openFailed.value = null
        endOpenWait()
        if (!drainingHistory) {
            replayActive.value = false
            replayProgress.value = 0
        }
        // A FULL replay keeps its bar; onReplayProgress(done) ends it and snaps.
    }

    /** Ask the core for older items (docs/TRANSCRIPT_MODEL.md). Outcomes arrive as
     *  on_item Upserts + a Window; there is no client-side buffer. */
    fun loadOlder(count: Int = 40) {
        if (!itemHasOlder.value || loadingOlder) return
        val sid = currentSession.value ?: return
        if (capabilitiesForSession(sid)?.loadSession != true) return
        setLoadingOlder(true)
        core.loadOlder(count.toUInt())
    }

    /** Insert-or-replace, ordered by the core's transcript position.
     *
     *  NOT an append: a row can arrive after rows that belong below it (an older
     *  page drained back in, an echo landing after the reply it prompted, a row
     *  re-delivered by a replay). Appending those put questions underneath their
     *  own answers and left hard refreshes looking broken. */
    /** Attachments that rode a prompt, by prompt text, consumed in send order.
     *  The core owns the row (identity, position, one row per prompt) and carries
     *  only a COUNT, so the pixels are matched back to the echoed row here. The
     *  queue handles two prompts with the same text; the id map keeps a
     *  re-delivered item's thumbnails. Not persisted: a reload replays text. */
    private val pendingAttachments =
        mutableMapOf<String, ArrayDeque<Pair<List<ImageBlock>, List<FileBlock>>>>()
    private val attachmentsByRow =
        mutableMapOf<String, Pair<List<ImageBlock>, List<FileBlock>>>()

    /** The attachments for a user item, gated by the core's count: a text-only
     *  prompt can share its text with an earlier attachment prompt and must not
     *  inherit its pixels. */
    private fun attachmentsFor(item: Item): Pair<List<ImageBlock>, List<FileBlock>>? {
        if (item.attachments == 0u) return null
        attachmentsByRow[item.id]?.let { return it }
        val queue = pendingAttachments[item.text] ?: return null
        val pair = if (queue.isEmpty()) null else queue.removeFirst()
        if (queue.isEmpty()) pendingAttachments.remove(item.text)
        if (pair != null) {
            attachmentsByRow[item.id] = pair
            if (attachmentsByRow.size > 512) {
                attachmentsByRow.remove(attachmentsByRow.keys.first())
            }
        }
        return pair
    }

    private fun upsertBubble(coreId: String, bubble: ChatMessage) {
        val idx = rowIndexOf(coreId)
        if (idx >= 0) {
            messages[idx] = bubble
            return
        }
        // `seq == 0` is a legitimate position (the first row after a repaint), so
        // the rule is purely ordinal: insert before the first row that outranks
        // this one. Every core row carries its own stamp — a group's calls
        // included; a row added without one would sort to the front.
        val at = messages.indexOfFirst { it.seq > bubble.seq }
        if (at < 0) messages.add(bubble) else messages.add(at, bubble)
    }

    /** One rich item as UI rows (a ToolGroup is one row per call). */
    private fun itemRows(item: Item): List<Pair<String, ChatMessage>> = when (item.kind) {
        // A group expands to one row per call (the chat UI re-groups them); the
        // run's framing rides on the first row, which is the group's anchor.
        ItemKind.TOOL_GROUP -> item.calls.mapIndexed { i, c ->
            c.id to ChatMessage("tool", c.title, detail = c.detail, toolCallId = c.id,
                                status = c.status, output = c.output, id = appIdFor(c.id),
                                summary = if (i == 0) item.summary else "",
                                // Each call carries the thinking that preceded IT, so the
                                // expanded run reads as think → act → think → act. Its own
                                // position keeps the run's rows together and in order.
                                stepThought = c.thought,
                                steps = c.steps,
                                seq = c.seq.toInt(),
                                stepId = item.id)
        }
        // A file the server shared: a card, not a tool chip. `files` carries the
        // reference (name, MIME, bytes, server path, digest) and never the bytes.
        ItemKind.FILE -> listOf(item.id to ChatMessage(
            "file", item.text, detail = item.detail, status = item.status,
            files = item.files.map {
                AttachedFile(it.name, it.mime, if (it.bytes > 0uL) it.bytes.toLong() else -1L,
                             path = it.path, sha256 = it.sha256)
            },
            id = appIdFor(item.id), seq = item.seq.toInt()))
        ItemKind.CHART -> listOf(item.id to ChatMessage(
            "chart", item.detail, id = appIdFor(item.id), seq = item.seq.toInt()))
        ItemKind.MCP_APP -> listOf(item.id to ChatMessage(
            "mcpapp", item.text, detail = item.detail, toolCallId = item.id,
            appKey = item.appKey, appHtml = appHtmlCache[item.appKey] ?: "",
            status = item.status, id = appIdFor(item.id), seq = item.seq.toInt(),
        ).also { fetchAppTemplate(item.appKey) })
        ItemKind.TOOL -> listOf(item.id to ChatMessage(
            itemRole(item.kind), item.text, detail = item.detail, toolCallId = item.id,
            status = item.status, output = item.output, id = appIdFor(item.id),
            summary = item.summary, stepThought = item.thought, stepId = item.id,
            steps = item.steps, seq = item.seq.toInt()))
        // The dev advisor's note: a row in the stream like a thought or a tool call, with its
        // severity in `detail`. Nothing is synthesized client-side any more — the core emits the
        // item, so a background chat keeps its notes in the store until it is opened.
        ItemKind.ADVISOR -> listOf(item.id to ChatMessage(
            "advisor", item.text, detail = item.detail,
            advisorSeverity = item.detail, id = appIdFor(item.id), seq = item.seq.toInt()))
        ItemKind.USER, ItemKind.THOUGHT, ItemKind.ERROR, ItemKind.AGENT -> {
            // The core carries the pixels now (Item::images, data URIs): the
            // row itself is authoritative, and the text-matching pixel queue
            // below is only the fallback for an older core library.
            val coreImages = dataUriBlocks(item.images)
            // The core's own record of the files a prompt carried: name, MIME and
            // size, which is what a bubble captions and what a replayed row still
            // knows. The send-time FileBlock queue is only a fallback (a prompt
            // echoed by an older core library carries a count, not records).
            val coreFiles = item.files.map {
                // 0 bytes is "unknown", not "empty": a row recovered from a
                // replayed link stub has a name and a path but no size, because
                // the stub carries none. A card with no size beats a card that
                // claims a 26 MB deck is empty.
                AttachedFile(it.name, it.mime, if (it.bytes == 0uL) -1L else it.bytes.toLong())
            }
            val att = if (coreImages.isEmpty() || coreFiles.isEmpty()) attachmentsFor(item) else null
            listOf(item.id to ChatMessage(
                itemRole(item.kind), item.text, id = appIdFor(item.id),
                card = item.card,
                images = coreImages.ifEmpty { att?.first ?: emptyList() },
                files = coreFiles.ifEmpty { att?.second?.map { it.toAttachedFile() } ?: emptyList() },
                // EVERY row carries its position. Omitting it here left all
                // text at seq 0, which the ordered insert then placed ABOVE the
                // first tool row — the transcript read as nothing but tool calls.
                seq = item.seq.toInt()))
        }
    }

    /** `data:<mime>;base64,<payload>` → ImageBlock (the core's Item::images). */
    private fun dataUriBlocks(uris: List<String>): List<ImageBlock> = uris.mapNotNull { uri ->
        Regex("data:([^;]+);base64,(.*)", RegexOption.DOT_MATCHES_ALL)
            .matchEntire(uri.trim())
            ?.destructured
            ?.let { ImageBlock(it.component1(), it.component2()) }
    }

    /** Fetch an MCP-App template once per key; the bubble renders as a plain tool
     *  row until it lands. The read uses the displayed session's owner and is refused
     *  unless that exact endpoint supports Goose's unstable resources API. Peer fetches
     *  stay disabled while the persisted cache is only keyed by app key, not endpoint. */
    private fun fetchAppTemplate(appKey: String) {
        if (appKey.isEmpty() || appHtmlCache.containsKey(appKey)) return
        val sid = currentSession.value ?: return
        if (!gooseSupported(sid)) return
        if (peerOf(sid) != null) return
        val sep = appKey.indexOf('|')
        if (sep <= 0) return
        // The read must route on a session the core has actually made active:
        // resources/read returns WITHOUT a callback otherwise (unstable.rs
        // `route` else-return), wedging the in-flight marker. In particular, never
        // substitute core.activeSessionId() when it belongs to another chat/peer.
        if (core.activeSessionId() != sid) return
        if (!appFetchInFlight.add(appKey)) return
        io {
            if (!gooseSupported(sid)) {
                appFetchInFlight.remove(appKey)
                return@io
            }
            unstable.resourcesRead(sid, appKey.substring(sep + 1), appKey.substring(0, sep))
        }
    }

    /** Retry template fetches skipped because no session was active yet (a paint
     *  can land before the wire rebinds). Called once Ready settles. */
    private fun refetchAppTemplates() {
        if (!gooseSupported(currentSession.value)) return
        messages.asSequence()
            .filter { it.role == "mcpapp" && it.appKey.isNotEmpty() && it.appHtml.isEmpty() }
            .map { it.appKey }
            .distinct()
            .forEach { fetchAppTemplate(it) }
    }



    /** The core's side-channel work count changed: hold (or release) the process for
     *  it. It is NOT a turn — no RunEnded will come — so it holds its own wake-lock
     *  owner and re-syncs the foreground service. */
    private fun onCoreHiddenWork(kind: String, count: Int) {
        noteApp("app: hiddenWork $kind=$count")
        applyHiddenWork(kind, count)
        syncService()
    }

    private fun applyHiddenWork(kind: String, count: Int) {
        if (count > 0) {
            hiddenWork[kind] = count
            wake.acquire("<hidden>", "hidden", kind)
        } else {
            hiddenWork.remove(kind)
            wake.release(wakeOwnerKey("hidden", "<hidden>", kind), "hidden-done", immediate = true)
        }
    }

    /** A backgrounded phone may have missed a `on_hidden_work` edge (the process was
     *  frozen while the review started or ended), so a foreground return asks the core
     *  for the authoritative counts instead of trusting the last callback (gh#121). */
    private fun reconcileHiddenWork() {
        val current = runCatching { core.hiddenWork() }.getOrNull() ?: return
        for (kind in hiddenWork.keys - current.keys) applyHiddenWork(kind, 0)
        for ((kind, count) in current) if (count > 0) applyHiddenWork(kind, count)
        syncService()
    }

    private fun onCoreRunEnded(sessionId: String, stopReason: String) {
        noteCoreEvent()
        // A delegate that ended is a lane whose status changed; the sheet must not keep
        // saying "running" after the turn is over.
        refreshActivity()
        noteApp("app: runEnded $sessionId stop=$stopReason shown=${sessionId == currentSession.value} current=${currentSession.value}")
        mirrorCoreLog()
        // The turn is over. A queued follow-up in this same chat re-acquires below,
        // before the short release grace expires, so the CPU hold never lapses
        // between back-to-back turns.
        wake.releaseSession(sessionId, "run-ended")
        // Every completion clears ITS chat; only the chat on screen owns the
        // busy/compacting/run-id state the UI draws. Capture the run BEFORE the
        // map loses it: the live notification below must give the core a run id
        // so the operator's push for this same turn can be deduped by identity.
        val endedRunId = activeRunIds[sessionId]
        inFlight.remove(sessionId)
        activeRunIds.remove(sessionId)
        // A steer is only ever confirmed by its own text reaching the transcript. Whatever
        // this turn DID echo is retired now; anything still flagged did not land, so it must
        // go back to being a queued card rather than sit behind a spinner forever. Do this
        // before the drain below: the reverted rows are candidates for the next turn.
        confirmSteers(sessionId)
        revertSteers(sessionId)
        // Per-session tracking lets a compaction that finished after a chat switch invalidate
        // that chat too. The status path removes the marker first, so this is a backstop only.
        val wasCompacting = compactingSessions.finish(sessionId)
        if (wasCompacting) forgetContextReport(sessionId)
        val shown = sessionId == currentSession.value
        if (shown) {
            compacting.value = false
            compactionStatus.value = ""
            // The turn is over: a filler still waiting has nothing left to cover.
            main.removeCallbacks(thinkingFiller)
            turnInFlight = false
            turnInFlightSession = null
            activeRunId = null
            activeRunIdState.value = null
            // Its bubble re-renders once as full Markdown (the plain-text pass was the
            // streaming one).
            streamingRowId.value = null
            // We got the authoritative completion straight from our own socket -- stop waiting
            // on the Stop-hook push for this turn so a later turn from another client in the
            // same (possibly shared) session doesn't spuriously match the stale flag.
            store.pendingPushSessionId = null
        }
        // Drain ONE prompt queued in THIS chat. The queue is per chat, and the
        // core routes by session id, so a background chat's next turn can start
        // while another chat is on screen.
        val queued = dequeueFor(sessionId)
        if (queued != null) {
            inFlight.add(sessionId)
            if (shown) {
                turnInFlight = true
                turnInFlightSession = sessionId
                busy.value = true
            } else {
                store.pendingPushSessionId = sessionId
            }
            sendPromptBlocks(queued.text, queued.images, queued.files, expect = sessionId)
            return
        }
        if (shown) {
            busy.value = false
            if (!appForeground) {
                // The live path: this app's own turn, so it is announced whenever the app is
                // not in front (announceAnyTurn). The empty-transcript fallback and the wording
                // come from the core, so the phone and the desktop read identically.
                val shownSession = currentSession.value
                val decision = decideNotifyRun(
                    PushEnvelope(PushKind.TURN, shownSession, lastAssistantText(), runId = endedRunId),
                    NotifyContext(
                        appVisible = appForeground,
                        // The chat on screen is the one this device can vouch for.
                        // Declaring it (and its bare roam peer label) is what makes
                        // the decision's replySession non-null for a roam turn.
                        armedSession = shownSession,
                        sessionTitle = sessions.value.firstOrNull { it.sessionId == shownSession }?.title,
                        // This path IS the announcer for a turn it watched end; the dedupe
                        // fields exist to silence the *other* path (the operator's push for
                        // the same turn), never a genuine second turn of our own.
                        announcedSession = null,
                        announcedSecsAgo = null,
                        announceAnyTurn = true,
                        armedOwner = roamPeer(shownSession)),
                    // Nothing was announced for this run yet.
                    null)
                if (decision.show) {
                    // The alert names its chat: an inline Reply taps back into THIS
                    // conversation even if the reader has moved on by then. Only the
                    // decision's verified target may go into a PendingIntent.
                    notifier.postMessage(decision.summary, decision.body, decision.replySession)
                    noteAnnouncedTurn(shownSession, endedRunId)
                }
            }
        }
        // A prompt still queued in any chat keeps the hold; an idle backgrounded app does
        // not. (The old rule also held the service for a merely-live wire, which is what
        // made the notification permanent; it now exists only while work is in flight.)
        syncService()
    }

    /** A session/endpoint boundary invalidates the old chat's picker and live model list.
     *  Saved defaults and the endpoint's provider inventory are deliberately retained. */
    private fun clearSessionConfigState() {
        config.value = emptyList()
        knownModels.value = emptySet()
        liveModelsFetchedFor = null
    }

    private fun onCoreConfig(options: List<CoreConfigOption>) {
        // The core emits a complete snapshot for the session that owns this
        // callback. Replace it rather than merging into the previous chat's
        // options: a full list may omit an option, and an unknown kind must not
        // resurrect the previous session's boolean/select metadata.
        if (options.isEmpty()) {
            clearSessionConfigState()
            return
        }
        config.value = coreConfigSnapshot(options)
        // A federated session's options are the PEER's (session/load passes them
        // through). Persisting them would overwrite the sticky local defaults with
        // the peer's model/provider, and fetching "supported models" would ask
        // the LOCAL provider registry about the peer's provider id. Display only.
        if (currentEndpointPeer != null) return
        // Persist only the established global picks so re-apply on reconnect can't drift.
        // Session-specific booleans (and any other session-only option) stay display-only.
        config.value.filter { shouldPersistConfigOption(it.id, it.kind) }.forEach {
            if (it.currentValue.isNotBlank()) store.saveOption(it.id, it.currentValue)
        }
        // Re-apply persisted picks once per connection (provider first for the model cascade).
        if (!desiredApplied) {
            desiredApplied = true
            val saved = store.savedOptions(optionIds)
            if (saved.isNotEmpty()) {
                val current = config.value.associate { it.id to it.currentValue }
                for (id in CONFIG_IDS) {
                    val want = saved[id] ?: continue
                    if (want.isNotBlank() && want != current[id]) core.setConfigOption(id, want)
                }
            }
        }
        // Models come from the SERVER, live, and are never persisted. This unstable
        // call is Main-only; standard ACP config options above remain usable on a
        // plain endpoint without Goose's provider inventory.
        if (!gooseSupported(null)) return
        val provider = config.value.firstOrNull { it.id == "provider" }?.currentValue ?: ""
        val needFetch = shouldFetchModels(provider, liveModelsFetchedFor)
        if (provider != liveModelsFetchedFor || needFetch) {
            // Provider changed (or first Config / retry after a failure): drop the previous
            // provider's list immediately so its slugs cannot be shown under the new one,
            // even briefly.
            knownModels.value = emptySet()
            liveModelsFetchedFor = provider
            if (needFetch) io { unstable.supportedModels(provider) }
        }
    }

    private fun onCorePermission(request: PermissionRequest) {
        // `toolCallId` IS the core's request id for permissions. Key the queue with it:
        // two peers can ask for approval at once, and answering one must never pop the
        // other. Owner/sessionId come from the core (never re-derived from the screen).
        val id = request.toolCallId
        val row = PendingPermission(
            requestId = id,
            event = AcpEvent.Permission(
                id, request.title, request.detail,
                request.options.map { PermOption(it.optionId, it.name, it.kind) }),
            owner = request.owner,
            sessionId = request.sessionId,
        )
        if (permissions.enqueueRequest(id, row) && !appForeground) notifier.postApprovalNeeded(request.title)
    }

    private fun onCoreSessionTouched(sessionId: String, title: String, updatedAt: String) {
        // Live title/updatedAt sync (auto-naming after the first turn, renames from any
        // client) — previously only visible after a full session re-list. A roam staging
        // touch (empty title, just a timestamp) is the green-dot signal: paint hasNew.
        sessions.value = sessions.value.map {
            if (it.sessionId == sessionId) it.copy(
                title = if (title.isNotBlank()) title else it.title,
                updatedAt = if (updatedAt.isNotBlank()) updatedAt else it.updatedAt,
                hasNew = it.hasNew || title.isBlank(),
            ) else it
        }
    }

    /** The stable on_projects path is never emitted by the core (projects are an unstable
     *  sources/list feature); kept for completeness. */
    private fun onCoreProjects(projects: List<ProjectSummary>) {
        this.projects.value = projects.map { it.toInfo() }
    }

    private fun onRoamPeerStatus(label: String, st: String) {
        noteApp("app: roam $label status=$st")
        mirrorCoreLog()
        if (st.startsWith("alert:")) {
            // An advisory on a link that is still up — `command_failed` emits `ready`
            // then `alert: <why>` when a `session/new` or `session/open` failed on a
            // healthy peer (gh#164: a failed new-chat used to leave the old busy screen
            // with no explanation). Do NOT overwrite the peer's `ready` with an alert
            // text: it is not a lifecycle state and every `roamStatus == "ready"` gate
            // would flip false. Show it once, keep the peer ready, and — if a new chat
            // was in flight — put the screen back on a usable state.
            backgroundNotice.value = st.removePrefix("alert:").trim()
            if (newChatPendingPeer == label) {
                newChatPendingPeer = null
                openFailed.value = st.removePrefix("alert:").trim()
                    .ifBlank { "Couldn't start a new chat on $label." }
            }
            return
        }
        roamStatus[label] = st
        // A terminal event means the dial/pair settled; the timeout watchdog (if armed) is moot.
        // So is the core's supervised reconnect — the supervisor owns that retry window.
        if (st == "ready" || st == "disconnected" || st.startsWith("error") ||
            st.startsWith("connecting: reconnect")) cancelRoamWatchdog(label)
        when {
            st == "ready" -> {
                refreshEndpointCapabilitiesForEndpoint("roam:$label")
                // A peer the app was re-dialing is back: stop the loop.
                endRetry("roam:$label")
                // A peer's `ready` once stood in for the open answer ("no chunks
                // lately" guess). It only means the DIAL is up — a chat on it can
                // still fail to load. onSessionOpened / onSessionOpenFailed own
                // the loading bar on this transport too.
                // A prompt typed while this peer was re-dialing (or while its
                // session/load was still binding) was queued, not sent. Now that the wire
                // is up and bound to the chat on screen, flush ONE — RunEnded drains the
                // rest, exactly like the main Ready path. Without this the queue waits for
                // a RunEnded that will never come.
                val sid = currentSession.value
                if (currentRoamPeer == label && sid != null &&
                    core.activeSessionId() == sid) {
                    if (!turnInFlight) {
                        dequeueFor(sid)?.let { p ->
                            store.pendingPushSessionId = sid
                            turnInFlight = true
                            turnInFlightSession = sid
                            busy.value = true
                            sendPromptBlocks(p.text, p.images, p.files, expect = sid)
                        }
                    }
                }
            }
            st == "disconnected" -> {
                capabilitiesByEndpoint.remove("roam:$label")
                if (newChatPendingPeer == label) newChatPendingPeer = null
                // A CLEAN end (the core only says this when close() ran — a transport drop
                // stays silent and re-dials), i.e. the user disconnected this peer.
                endRetry("roam:$label")
                if (currentRoamPeer == label) {
                    val owned = currentSession.value
                    currentRoamPeer = null
                    replayActive.value = false   // no wire = nothing more to load
                    endOpenWait()
                    if (peerOf(owned) == label) {
                        // Release the turn BEFORE the session is dropped, or the queue
                        // below it stays parked behind a turn with no wire left to end it.
                        owned?.let { releaseTurnForLostWire(it) }
                        discardRepaint()
                        messages.clear(); currentSession.value = null
                    }
                }
                sessions.value = sessions.value.filterNot { peerOf(it.sessionId) == label }
                if (currentRoamPeer == null) status.value = "not connected"
            }
            st.startsWith("error") -> {
                capabilitiesByEndpoint.remove("roam:$label")
                // The peer's dial gave up, but the CHAT is not lost: the core owes a resume
                // on the next successful dial, so keep it bound to this peer and let the
                // re-dial repaint it. Handing the screen back to the main connection here
                // (currentRoamPeer = null) is what let the next main Ready "repair" it by
                // opening a roam id on the wrong wire — a different chat, or a failed open,
                // for a peer that was about to come back on its own.
                if (currentRoamPeer == label) { replayActive.value = false; endOpenWait() }
                // A settled dial failure is terminal for the turn it owned: nothing will
                // ever end it on that wire. Use the recorded turn owner first — the reader
                // may have switched to a different chat on the same peer (or away from it).
                listOf(turnInFlightSession, currentSession.value)
                    .firstOrNull { it != null && peerOf(it) == label }
                    ?.let { releaseTurnForLostWire(it) }
                status.value = "roam: $label — ${st.removePrefix("error:")}"
                // A terminal dial error is exactly what the user needs to read: do NOT
                // start another automatic dial here. The core already spent its six
                // attempts; re-dialing one second later replaced this status with
                // "connecting" and erased the reason — the "flashed error" the user saw.
                // Recovery is explicit (the card's Retry / Connect) or a fresh chance on
                // a foreground return (redialFallenRoamPeers), one attempt each.
            }
            // In-flight phases (connecting: dialing/handshake/listing sessions): show which
            // step the dial is on, so a stall is visible instead of a static "connecting…".
            st.startsWith("connecting") -> {
                if (currentRoamPeer == label) status.value = "roam: $label — ${st.removePrefix("connecting: ")}"
            }
            else -> {}
        }
    }

    private fun onRoamSessions(label: String, sessions: List<SessionSummary>) {
        // The peer's list is a hint: the CORE's unified list is authoritative for
        // both drawer tabs and the landing page's recent rows. Only an older core
        // without `allSessions` needs the old additive merge here.
        val all = coreAllSessions()
        if (all != null) {
            publishSessions(all)
        } else {
            val infos = sessions.map { it.toInfo() }
            this.sessions.value =
                this.sessions.value.filterNot { peerOf(it.sessionId) == label } + infos
        }
    }

    /** A fresh chat was created on the peer (session/new reply). Open it,
     *  like tapping it in the drawer: the core has already routed to it. */
    private fun onPeerNewSession(label: String, sessionId: String) {
        if (newChatPendingPeer == label) newChatPendingPeer = null
        openSession("roam:$label:$sessionId")
        // A prompt typed while the peer was creating the chat carries sessionId == null
        // (the screen had no id yet — `beginNewRoamChat` cleared it). Re-key it onto the
        // new session and, when its wire can take it, send ONE (RunEnded drains the
        // rest). Without this the bubble parks in the queue forever: the null key matches
        // no `dequeueFor(sid)`.
        val sid = currentSession.value
        if (sid == "roam:$label:$sessionId" && pendingSends.any { it.sessionId == null }) {
            bindOrphanSends(sid)
            if (roamStatus[label] == "ready" && core.activeSessionId() == sid && !turnInFlight) {
                dequeueFor(sid)?.let { p ->
                    store.pendingPushSessionId = sid
                    turnInFlight = true
                    turnInFlightSession = sid
                    inFlight.add(sid)
                    busy.value = true
                    sendPromptBlocks(p.text, p.images, p.files, expect = sid)
                }
            }
        }
    }

    /** The running turn's run id (steer key), or null when no turn is live. */
    @Volatile private var activeRunId: String? = null
    val activeRunIdState = mutableStateOf<String?>(null)
    private fun onCoreActiveRun(sessionId: String, runId: String) {
        noteCoreEvent()
        noteApp("app: activeRun $sessionId run=${runId.take(8)} shown=${sessionId == currentSession.value}")
        if (runId.isEmpty()) {
            wake.releaseSession(sessionId, "run-cleared")
        } else {
            wake.acquire(sessionId, "run", runId)
        }
        // Run ids are per session: keep them all so switching back to a running
        // chat restores steer/busy, and a completion for a background chat never
        // touches the chat on screen.
        if (runId.isEmpty()) {
            // The steer key dies with the run, but the busy state belongs to
            // `onRunEnded`: a queued follow-up may already have restarted this
            // chat, and this (possibly late) event must not clear it.
            activeRunIds.remove(sessionId)
            if (sessionId == currentSession.value) {
                activeRunId = null
                activeRunIdState.value = null
            }
            // ...but "wait for RunEnded" is only safe if RunEnded is still coming.
            // When the CORE already released the turn, its own finish decision is
            // IGNORED and no RunEnded is ever emitted — leaving the chat on
            // "working…" with the composer saying "Queue message…" while nothing
            // runs, and a message typed there goes out with no turn to answer it
            // (measured 2026-11-08: the prompt reached goose, the screen showed
            // nothing until a refresh reset the turn state). The core is the
            // authority: if it holds no turn for this chat and nothing is parked,
            // release it here.
            if (sessionId == currentSession.value && busy.value && queuedFor(sessionId) == 0 &&
                !runCatching { core.turnInFlight(sessionId) }.getOrDefault(false)
            ) {
                noteApp("app: released a turn the core does not hold")
                inFlight.remove(sessionId)
                turnInFlight = false
                turnInFlightSession = null
                busy.value = false
                streamingRowId.value = null
            }
            return
        }
        activeRunIds[sessionId] = runId
        inFlight.add(sessionId)
        if (sessionId == currentSession.value) {
            activeRunId = runId
            activeRunIdState.value = runId
            // A live run id on the session ON SCREEN is a running turn, whoever
            // started it (this app before a reconnect, or another client).
            turnInFlight = true
            turnInFlightSession = sessionId
            busy.value = true
        }
    }

    private fun onUnstableError(method: String, message: String) {
        // A dead dictation call must clear "Transcribing…" and say why, without
        // dropping out of conversation mode (the loop is still listening).
        if (method.startsWith("_goose/unstable/dictation")) {
            clearVoiceRequest()
            voiceNotice.value = message
            if (voiceState.value == VoiceState.TRANSCRIBING) voiceState.value = VoiceState.LISTENING
        }
        // A failed sidebar/config refresh is not the conversation's problem: no
        // transcript bubble. But the flags those calls set MUST clear, or the failure
        // sticks: a dead tools/list left `discovering` armed and the NEXT tools reply
        // triggered a spurious allowlist write; a dead extensions/list left the sheet
        // spinning.
        // The create/skill dialogs await this (see createProject/saveSkill)
        // — capture before the quiet/snackbar classification, which only decides SURFACING.
        if (method == "_goose/unstable/sources/create") pendingCreateError = message
        if (method == "_goose/unstable/sources/update") pendingSkillError = message
        if (method.startsWith("_goose/unstable/tools/list")) discovering = null
        if (method.startsWith("_goose/unstable/config/extensions/list")) extensionsBusy.value = false
        // A failed config RPC leaves the screen spinner spinning forever — including the
        // confirm/read after a write — even though the failure is already reported below.
        if (method.startsWith("_goose/unstable/config")) configBusy.value = false
        // A failed model fetch must not pin the once-per-provider guard: a retry on the
        // next Config event / sheet open is how a transient provider error recovers.
        if (method.startsWith("_goose/unstable/providers/supported-models/list"))
            liveModelsFetchedFor = null
        // A peer-addressed config call that failed never replies with a value, so the
        // pending-peer marker would stay armed and file the NEXT read under that endpoint.
        // Abandon the whole batch rather than leave it armed: the realistic failure is both
        // reads dying together (an offline endpoint answers `peer:<label>` before either
        // call is made), and a half-answer is not worth filing anywhere.
        if (pendingPeerConfigRead != null &&
            (method == "peer:$pendingPeerConfigRead" || method.startsWith("_goose/unstable/config/read"))) {
            pendingPeerConfigRead = null
            pendingPeerConfigKeys.clear()
        }
        // Automatic probes (fired at connect / on screen open) are background traffic —
        // only user-initiated calls; a dead probe (e.g. supported-models against a
        // provider the box can't reach) must not greet the user with an alarm at login.
        val quiet = listOf(
            "_goose/unstable/tools/list",
            "_goose/unstable/session/extensions/list",
            "_goose/unstable/providers/supported-models/list",
            "_goose/unstable/sources/list",
            "_goose/unstable/session/info",
            "_goose/unstable/session/update",
        ).any { method.startsWith(it) }
        if (quiet) { android.util.Log.w("Grouse", "quiet probe error: $method: $message"); return }
        backgroundNotice.value = "$method: $message"
        android.util.Log.w("Grouse", "background rpc error: $method: $message")
    }

    private fun onRecipes(json: String) {
        recipes.value = parseRecipes(json)
    }

    private fun onSchedules(json: String) {
        schedules.value = parseSchedules(json)
    }

    private fun onUnstableProjects(json: String) {
        val parsed = parseProjects(json)
        if (shouldPersistProjectsCache(parsed, projects.value)) {
            store.projectsCache = json
        }
        projects.value = parsed
    }

    private fun onSkills(json: String) {
        skills.value = parseSkills(json)
    }

    private fun onTools(sessionId: String, toolsJson: String) {
        val g = group(parseToolNames(toolsJson))
        val target = discovering
        if (target != null) {
            // Catalogue read: STASH it (the group key is the tool-name prefix,
            // which is the extension KEY). The commit + restore/detach waits for
            // the session-extensions re-list the core always sends second after
            // the peek's add -- only that proves the transient attach took. A
            // peeked extension that failed to start lists nothing, exactly like
            // a genuinely tool-less one; committing on the tools reply alone
            // would strand a false "known: 0 tools" and kill a recoverable
            // row's arrow forever.
            pendingCatalog = target to g[target.configKey].orEmpty()
            discovering = null
        } else if (sessionId == core.activeSessionId() || sessionId == currentSession.value) {
            sessionTools.value = g
        }
    }

    private fun onExtensions(json: String) {
        extensions.value = parseGlobalExtensions(json)
        extensionsBusy.value = false
    }

    private fun onSessionExtensions(sessionId: String, json: String) {
        // Only the session the UI is showing (stale replies from a switched session must
        // not clobber the current sheet).
        if (sessionId != currentSession.value || !gooseSupported(sessionId)) return
        val infos = parseSessionExtensions(json, peerOf(currentSession.value) != null)
        // Key space, not display names: remove is keyed by extensionKey and the tool
        // prefix is the key, so the whole sheet matches on configKey.
        sessionExtensionNames.value = infos.map { it.configKey }
        sessionExtensionInfos.value = infos
        // A re-listed name is attached again; its detached-row copy is stale.
        detachedPeerExts.value = detachedPeerExts.value.filterNot { it.configKey in sessionExtensionNames.value.toSet() }
        // Deferred peek commit (see onTools). This re-list always follows the
        // peek's add and proves whether the transient attach took effect.
        val pc = pendingCatalog
        if (pc != null) {
            pendingCatalog = null
            val (peeked, full) = pc
            val wasAttached = discoveringWasAttached
            discoveringWasAttached = false
            val attachedNow = peeked.configKey in sessionExtensionNames.value
            if (attachedNow) {
                toolCatalog.value = toolCatalog.value + (catKey(peeked) to full)
                store.toolCatalogCache = encodeToolCatalog(toolCatalog.value)
                if (wasAttached) {
                    // Restore the session's real restriction for the peeked row.
                    val allowed = (peeked.raw["available_tools"] as? JsonArray)
                        ?.mapNotNull { it.jsonPrimitive.contentOrNull }?.toSet().orEmpty()
                    setSessionTools(peeked, if (allowed.isEmpty()) full.toSet() else allowed)
                } else {
                    // It was detached before the peek — detach it again and
                    // re-pull the truth; the list is now known for free.
                    val sid = sessionId
                    sessionExtensionNames.value = sessionExtensionNames.value - peeked.configKey
                    if (gooseSupported(sid)) io { unstable.sessionExtensionsRemove(sid, peeked.configKey) }
                    refreshToolsForSession(sid)
                }
            } else if (wasAttached) {
                // The peek removed an ATTACHED row whose add then failed (e.g.
                // the server could not start the extension) — repair it. The
                // catalogue stays unknown, so the arrow survives for a retry.
                val sid = sessionId
                if (gooseSupported(sid)) io {
                    unstable.sessionExtensionsAdd(sid, toExtensionDto(peeked.raw).toString())
                }
            }
        }
    }

    private fun onConfigValue(key: String, value: String) {
        // The explicit read_ex variants namespace their key (`config:` / `secret:`) because
        // the callback has no is_secret flag. read-all replies are bare and ordinary — a
        // fallback "is this a known secret?" would misclassify an ordinary key that shares a
        // name with one in goose's secret store.
        val (bare, isSecret) = when {
            key.startsWith(GOOSE_SECRET_KEY_PREFIX) ->
                key.removePrefix(GOOSE_SECRET_KEY_PREFIX).trim() to true
            key.startsWith(GOOSE_PLAIN_KEY_PREFIX) ->
                key.removePrefix(GOOSE_PLAIN_KEY_PREFIX).trim() to false
            else -> key.trim() to false
        }

        // A peer's reply arrives on this same callback, so file it before anything global
        // sees it: an endpoint's pin is not the main server's, and letting it through would
        // repaint the global row with another box's value. The marker clears after the
        // second expected key, so a global read queued later cannot be swallowed.
        val peer = pendingPeerConfigRead
        if (peer != null && bare in pendingPeerConfigKeys) {
            pendingPeerConfigKeys.remove(bare)
            peerConfig.getOrPut(peer) { mutableStateMapOf() }[bare] = value
            if (pendingPeerConfigKeys.isEmpty()) pendingPeerConfigRead = null
            return
        }

        when (key) {
            "GOOSE_CONTEXT_LIMIT" -> serverContextLimit.value = value
            "GOOSE_FAST_MODEL" -> serverFastModel.value = value
        }
        // An absent pin reads back as "": that IS the unset state, so it is assigned rather
        // than skipped — the advisor row must be able to go back to "Chat's model" without a
        // restart. (The serverConfig guard below still protects a just-picked value there.)
        when (bare) {
            ADVISOR_MODEL_KEY -> advisorModel.value = value
            ADVISOR_PROVIDER_KEY -> advisorProvider.value = value
        }
        // Don't let an empty/absent server read clobber an optimistic value the user just
        // picked — goose's read for a key it doesn't recognize returns "". Without this,
        // a just-selected provider would flash back to a blank row on the confirming read.
        if (value.isNotBlank() || serverConfig[key].isNullOrBlank()) serverConfig[key] = value

        if (isSecret) knownSecretConfigKeys.add(bare)
        gooseConfig[gooseConfigEntryKey(bare, isSecret)] = value
        configBusy.value = false
    }

    private fun onSupportedModels(provider: String, modelsJson: String) {
        // Straight replace, in memory only. Ignore a reply for a provider we have since
        // switched away from, so a slow response can't repopulate the wrong list.
        val currentProvider = config.value.firstOrNull { it.id == "provider" }?.currentValue.orEmpty()
        knownModels.value = nextKnownModels(currentProvider, provider, modelsJson, knownModels.value)
        if (provider == currentProvider && provider.isNotBlank()) liveModelsFetchedFor = provider
    }

    private fun onCompactionStatus(sessionId: String?, message: String) {
        // The callback captured the owner before posting; re-check it here so a queued status
        // from chat A cannot arm, clear, or invalidate chat B after a switch.
        if (sessionId != core.activeSessionId()) return
        // The core gates these to the DISPLAYED session (the unstable dispatch
        // drops notifications whose sessionId is not what is on screen), so a
        // scheduled run compacting in the background can no longer light the
        // spinner here. Still keep the text-level gates tight: only arm on the
        // phrases goose actually uses for the RUNNING compaction, clear on its
        // terminators, and trust the run-ended backstop below for everything
        // else. If a future goose upgrade rewords these, this just stops
        // firing (fails safe: no spinner, never a wrong one).
        val m = message.lowercase()
        val arming = m.contains("compacting") ||
            (m.contains("compaction") && (m.endsWith("...") || m.endsWith("…")))
        val done = m.contains("complete") || m.contains("error") ||
            m.contains("failed") || m.contains("cleared")
        if (arming && !done) {
            compactingSessions.start(sessionId)
            compacting.value = true
            compactionStatus.value = message
        } else if (done) {
            val wasCompacting = compactingSessions.finish(sessionId)
            compacting.value = false
            compactionStatus.value = ""
            // The transcript was rewritten under the panel: its cached measurement describes
            // the conversation that no longer exists (the donut refreshes itself from
            // usage_update; the breakdown does not, and kept showing the pre-compaction
            // numbers). Guarded on `wasCompacting` so an unrelated "… failed" line cannot
            // spend a tokenization.
            if (wasCompacting) forgetContextReport(sessionId)
        }
    }

    private fun onMessageUsage(outputTokens: ULong, elapsedMs: ULong, timeToFirstTokenMs: ULong, cost: Double) {
        val elapsed = elapsedMs.toLong()
        if (elapsed <= 0) return   // can't derive a tok/s rate from a zero/missing duration
        val ev = AcpEvent.MessageUsage(
            outputTokens.toInt(), elapsed, timeToFirstTokenMs.toLong(),
            cost.takeIf { it > 0 })
        lastMessageUsage.value = ev
        // Stamp the reply this belongs to. Usage arrives at the end of a turn, so the
        // most recent assistant message is the one it describes.
        val idx = messages.indexOfLast { it.role == "assistant" }
        if (idx >= 0) messages[idx] = messages[idx].copy(usage = ev)
    }

    private fun onAppResource(key: String, html: String) {
        appFetchInFlight.remove(key)
        if (html.isNotBlank()) {
            appHtmlCache[key] = html
            // Persist so the next cold start paints the pin (and any replay) with no fetch.
            store.appTemplates = appHtmlCache.filterValues { it.isNotEmpty() }
            for (i in messages.indices)
                if (messages[i].role == "mcpapp" && messages[i].appKey == key && messages[i].appHtml.isEmpty())
                    messages[i] = messages[i].copy(appHtml = html)
        }
    }

    private val elicitSeq = java.util.concurrent.atomic.AtomicInteger(1)

    /** A tool/extension requested structured input (elicitation/create, form mode).
     *  The core now sends (owner, requestId, schema): the id is the responder key and the
     *  owner names the wire that must receive the answer. */
    private fun onElicitation(
        owner: String,
        requestId: String,
        schemaJson: String,
        sessionId: String = "",
        portable: Boolean = false,
    ) {
        val schema = try {
            Json.parseToJsonElement(schemaJson).jsonObject
        } catch (e: Exception) { null } ?: return
        val required = (schema["required"] as? JsonArray).orEmpty()
            .mapNotNull { it.jsonPrimitive.contentOrNull }.toSet()
        val fields = (schema["properties"] as? JsonObject).orEmpty().entries.map { (name, raw) ->
            val o = raw as? JsonObject ?: JsonObject(emptyMap())
            // Single-select comes as either untagged `enum` values or titled `oneOf`
            // [{const, title}] options; both collapse to Choice(value, label).
            val options =
                (o["oneOf"] as? JsonArray).orEmpty().mapNotNull { el ->
                    val eo = el as? JsonObject ?: return@mapNotNull null
                    val v = eo["const"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
                    Choice(
                        v,
                        eo["title"]?.jsonPrimitive?.contentOrNull ?: v,
                        eo["description"]?.jsonPrimitive?.contentOrNull ?: "",
                    )
                }.ifEmpty {
                    (o["enum"] as? JsonArray).orEmpty().mapNotNull { el ->
                        el.jsonPrimitive.contentOrNull?.let { Choice(it, it) }
                    }
                }
            AcpEvent.ElicitField(
                name = name,
                type = o["type"]?.jsonPrimitive?.contentOrNull ?: "string",
                title = o["title"]?.jsonPrimitive?.contentOrNull ?: name,
                description = o["description"]?.jsonPrimitive?.contentOrNull ?: "",
                options = options,
                required = name in required,
            )
        }
        val id = serverRequestId(requestId, "elicit", elicitSeq.getAndIncrement())
        val schemaTitle = schema["title"]?.jsonPrimitive?.contentOrNull
            ?.takeIf { it.isNotBlank() } ?: "Input requested"
        val schemaMessage = schema["description"]?.jsonPrimitive?.contentOrNull
            ?.takeIf { it.isNotBlank() } ?: "Input requested"
        // requestKey is now the SERVER's id: it keys both the queue and the sheet's saved
        // form state, so a redelivery cannot create a second sheet for the same request.
        elicitations.enqueueRequest(id, PendingElicitation(
            requestId = id,
            event = AcpEvent.Elicitation(
                id,
                schemaMessage,
                schemaTitle,
                fields,
                portable = portable),
            owner = owner,
            sessionId = sessionId,
        ))
    }

    /** A recipe with declared parameters, started via _meta.recipeId. Rendered through the
     *  SAME form UI as elicitations; the answer is routed to respond_recipe_params by the
     *  `recipeParams` flag, because the response shapes differ. */
    private fun onRecipeParams(owner: String, requestId: String, parametersJson: String) {
        val params = try {
            Json.parseToJsonElement(parametersJson) as? JsonArray
        } catch (e: Exception) { null } ?: return
        val fields = params.mapNotNull { el ->
            val o = el as? JsonObject ?: return@mapNotNull null
            val key = o["key"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val default = o["default"]?.jsonPrimitive?.contentOrNull
            val desc = o["description"]?.jsonPrimitive?.contentOrNull ?: ""
            AcpEvent.ElicitField(
                name = key,
                type = o["input_type"]?.jsonPrimitive?.contentOrNull ?: "string",
                title = key,
                // No `default` slot in the form model — surface it in the description so
                // the value is at least visible and copyable.
                description = if (default != null) "$desc (default: $default)" else desc,
                options = (o["options"] as? JsonArray).orEmpty().mapNotNull {
                    it.jsonPrimitive.contentOrNull?.let { v -> Choice(v, v) }
                },
                required = o["requirement"]?.jsonPrimitive?.contentOrNull == "required",
            )
        }
        val id = serverRequestId(requestId, "recipeparams", elicitSeq.getAndIncrement())
        elicitations.enqueueRequest(id, PendingElicitation(
            requestId = id,
            event = AcpEvent.Elicitation(
                id,
                "This recipe needs parameters", "Recipe parameters", fields,
                recipeParams = true),
            owner = owner,
            // Raised from the recipe catalog, not a chat: always shown where it was asked.
            sessionId = "",
        ))
    }

    // ---------------------------------------------------------------------------
    // The core connect entry point (all session opens funnel through here)
    // ---------------------------------------------------------------------------

    @Synchronized
    private fun open(
        resume: String? = null,
        cwd: String? = null,
        kind: SessionKind? = null,
        attachOnly: Boolean = false,
    ) {
        // CHOKE POINT: every main-wire connect/resume/new session ends up here. Nothing below
        // (including connectResume with the stored secret key) runs while the screen is locked.
        if (!permitted(AgentIntent.CONNECT)) return
        // A fresh intent is a fresh chance to repair a superseded open (see onCoreReady).
        reopenAttemptedFor = null
        // If a reset/create-assistant is pending but THIS open isn't the one that scheduled
        // it, abandon it so a later unrelated Ready can't complete a stale rename. (Explicit
        // newSession/openSession already clear the flag; this is the belt-and-suspenders.)
        if (pendingAssistantRename && resume != null) pendingAssistantRename = false
        // Single-flight: if already connecting, queue this open for after Ready. An attach
        // asks for nothing but the wire, which a connect in flight is already bringing up —
        // queueing it as a session/new would mint one instead.
        if (connecting) {
            if (attachOnly) return
            if (resume != null) {
                pendingResumeAfterConnect = resume
                // The wire is still coming up, but the chat's saved rows need no wire.
                // Without this the chat tapped during a connect (a notification on a cold
                // start, a tap right after unlocking) showed the empty new-chat page until
                // the connect finished, then filled in. Ready still opens it properly.
                if (currentRoamPeer == null && currentSession.value == resume) {
                    replayActive.value = false
                    beginOpenWait()
                    core.loadCachedTranscript(resume)
                }
            }
            else pendingNewSessionAfterConnect = true
            return
        }
        // Live reuse (core already Ready on same host/port/key) must not
        // flip to `connecting`/`Loading 0` — the wire stays up. Only a true
        // reconnect (new host/port/key or no wire) shows connecting.
        val base = currentServerConfig()
        // `connected()` (the wire is up), not `ready()` (a session is bound): an attached
        // wire has no session and is still perfectly reusable — dialling again for every
        // first open would throw away the socket the attach just built.
        val canReuseLive = core.connected() && lastConfig != null && lastConfig == base
        // A new main connection can't receive the old main turns' RunEnded, so clear
        // those here. Otherwise a hung/dropped turn leaves busy=true and every new chat +
        // reconnect inherits a stuck "goose is thinking…" with nothing sent. Same logic
        // for compacting.
        //
        // NOT for an attach (the chat on screen belongs to a PEER, whose turn this wire
        // never carried — wiping it froze a peer's streaming reply every time the main
        // socket dropped), and NOT for a live REUSE: the same connection still streams
        // its turns and still delivers their RunEnded. Clearing there wiped the in-flight
        // set, run ids and wake owners of every chat — roam peers included — on every
        // open (gh#111).
        if (!attachOnly && !canReuseLive) clearTurnState()
        if (!canReuseLive) {
            live = false; connecting = true; online.value = false
            liveModelsFetchedFor = null
            desiredApplied = false
        } else {
            // Reuse: keep `live`/`online` as-is; per-chat turn state is re-derived
            // from the surviving turns by resetTurnRouting when the chat opens.
            liveModelsFetchedFor = null
            desiredApplied = false
        }
        // The core defaults the model-written run labels ON and keeps the flag for the
        // process; push the stored preference so an OFF setting survives a restart.
        core.setRunSummaries(store.runSummaries)
        core.setAdvisor(store.advisor)
        core.setImageRescale(store.rescaleImages)
        // Resuming means content is on its way, but a cached chat paints within
        // milliseconds: the tap only waits ([openPending]), and the spinner and the
        // "Loading…" bar appear only if nothing painted in time or the core reports replay
        // progress (which it does only when nothing is on screen). A new chat is empty by
        // definition and never waits.
        //
        // Only when the chat being resumed IS the one on screen: the main wire also
        // reconnects in the background while a roam chat is displayed, and that must not
        // touch the wait of a conversation it has nothing to do with.
        val resumesOnScreen = currentRoamPeer == null &&
            (currentSession.value == null || currentSession.value == resume)
        if (resumesOnScreen) {
            replayActive.value = false
            if (resume != null) beginOpenWait() else endOpenWait()
        }
        replayProgress.value = 0
        // Set the gates before a cold connect: its initial session/new is built
        // during the handshake, before the post-connect synchronization below.
        core.setFeatures(store.features)
        core.setGrouseTools(store.grouseTools)
        core.setProjectsEnabled(store.projectsEnabled)
        syncProjectGates()
        core.setAssistantStack(store.assistantEnabled)
        // A fresh config (first connect of the process, or host/port/key/cwd changed) needs a
        // real `connect()` — the core's new/open intents reuse the LAST config only. connect()
        // is the one blocking core intent (bounded ≤15s), so it runs on a worker thread.
        // So does an attach whose wire is down: nothing else would dial for it (`openMustDial`).
        if (openMustDial(configChanged = lastConfig != base, wireUp = canReuseLive, attachOnly = attachOnly)) {
            lastConfig = base
            // Warm the freshness table + session dir so connect_resume's
            // suppress-vs-replay decision can match the cache stamp (no wire
            // replay on a cold start into an unchanged chat).
            core.listSessions()
            // A recipe/project pending on a cold start rides the connect's session/new
            // (gap 4 + grouse#5 P0: the core's connect() takes initial_recipe_id /
            // initial_project_id), so the transient session IS the target — no orphan.
            // An attach creates no session, so nothing is consumed.
            val cfg = if (attachOnly) base
                      else base.copy(initialRecipeId = pendingRecipeId, initialProjectId = pendingProjectId)
            if (!attachOnly) {
                pendingRecipeId = null
                pendingProjectId = null
            }
            val target = resume.takeIf { !attachOnly }
            Thread({
                // Resume the known chat directly. `connect()` would bind a
                // throwaway `session/new` first and the deferred open then
                // abandoned it — the empty "New Chat" the server listed on
                // every reopen. connect_resume binds the target, no orphan.
                //
                // With NO target there are two different intents, and the difference is
                // what is on screen: `newSession` wants a brand-new chat (`connect()`),
                // while an attach wants the wire and nothing bound on it, because the chat
                // being shown belongs to a peer or to no chat at all — resuming one would
                // display it over that screen (`hub.display` + `replace_rich`).
                if (target != null) core.connectResume(cfg, target)
                else if (attachOnly) core.connectAttach(cfg)
                else core.connect(cfg)
                // The boundary is a core setting, and the core is rebuilt on reconnect: push
                // both levels every time a wire comes up.
                core.setFeatures(store.features)
                core.setGrouseTools(store.grouseTools)
                core.setProjectsEnabled(store.projectsEnabled)
                syncProjectGates()
                core.setAssistantStack(store.assistantEnabled)
                // connect() returned: either Ready arrived (fine) or the bounded wait timed
                // out / the handshake failed (the core emits no error status for the
                // never-connected case — surface it here so the UI doesn't hang on
                // "Connecting…" forever; a LATE Ready still overrides via live).
                main.post {
                    if (!live && connecting) {
                        connecting = false
                        online.value = false
                        status.value = "can't reach ${cfg.host}:${cfg.port} — check host, port and key (empty port = 443)"
                    }
                }
            }, "grouse-core-connect").apply { isDaemon = true; start() }
            return
        }
        if (resume != null) {
            // An explicit open supersedes any deferred first-connect resume.
            pendingResumeAfterConnect = null
            core.openSession(resume)
        }
        // An attach on a live wire is already satisfied: it is up, and nothing is bound.
        // (An attach on a DEAD wire dialed above.)
        else if (!attachOnly) core.newSessionWithMode(pendingRecipeId.also { pendingRecipeId = null },
                                     pendingProjectId.also { pendingProjectId = null },
                                     pendingMode.also { pendingMode = null })
    }

    private fun currentServerConfig(): ServerConfig = ServerConfig(
        host = store.host,
        // Empty port = the wss default (443). The old client let OkHttp resolve an empty
        // port to 443; goosed on goose.gauvin.id only listens on 443 (3284 is LAN-only),
        // so defaulting to 3284 here broke the "host + key, no port" setup that worked.
        port = store.port.toUShortOrNull() ?: 443u,
        secretKey = store.secretKey,
        // Verification is on by default (the goosed public host serves a WebPKI-valid
        // Let's Encrypt chain). Self-signed tailnet hosts opt out in the Connect screen;
        // a private CA can be supplied instead. trust-all was a silent MITM downgrade.
        useTls = true,
        acceptInvalidCerts = !store.verifyTls,
        caCertPem = store.caCertPem.takeIf { it.isNotBlank() },
        cwd = store.workingDir,
        autoConnect = true,
        clientId = "grouse",
        initialRecipeId = null,
        initialProjectId = null,
    )
    // ---------------------------------------------------------------------------
    // Unstable payload parsers (the core hands the raw JSON reply payloads)
    // ---------------------------------------------------------------------------

    private fun parseProjects(json: String): List<ProjectInfo> {
        val arr = try { Json.parseToJsonElement(json) as? JsonArray } catch (e: Exception) { null } ?: return emptyList()
        return arr.mapNotNull { el ->
            val o = el as? JsonObject ?: return@mapNotNull null
            val path = o["path"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val name = o["name"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val slug = path.substringAfterLast('/').removeSuffix(".md")
            val content = o["content"]?.jsonPrimitive?.contentOrNull ?: ""
            ProjectInfo(
                id = slug.ifEmpty { name },
                name = name,
                description = o["description"]?.jsonPrimitive?.contentOrNull ?: "",
                path = path,
                root = content.lineSequence()
                    .firstOrNull { it.trim().startsWith("root:") }
                    ?.substringAfter("root:")?.trim().orEmpty(),
                content = content,
            )
        }.sortedBy { it.name.lowercase() }
    }

    private fun parseSkills(json: String): List<SkillInfo> {
        val arr = try { Json.parseToJsonElement(json) as? JsonArray } catch (e: Exception) { null } ?: return emptyList()
        return arr.mapNotNull { el ->
            val o = el as? JsonObject ?: return@mapNotNull null
            SkillInfo(
                name = o["name"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null,
                description = o["description"]?.jsonPrimitive?.contentOrNull ?: "",
                content = o["content"]?.jsonPrimitive?.contentOrNull ?: "",
                path = o["path"]?.jsonPrimitive?.contentOrNull ?: "",
                global = o["global"]?.jsonPrimitive?.booleanOrNull ?: false,
                writable = o["writable"]?.jsonPrimitive?.booleanOrNull ?: false,
            )
        }.sortedBy { it.name.lowercase() }
    }

    private fun parseToolNames(json: String): List<String> {
        val arr = try { Json.parseToJsonElement(json) as? JsonArray } catch (e: Exception) { null } ?: return emptyList()
        return arr.mapNotNull { (it as? JsonObject)?.get("name")?.jsonPrimitive?.contentOrNull }
    }

    companion object {
        /** Retries for a refused foreground-service start, and the gap between them. */
        private const val SERVICE_START_RETRIES = 2
        private const val SERVICE_START_RETRY_MS = 2_000L

        /** Server-side name of the persistent assistant thread (see docker/llm/goose-recipes).
         *  Renamed from "goose-assistant" 2026-07-28 -- coordinated with sessions.db, since
         *  resolution on all sides is an exact title match. */
        const val ASSISTANT_TITLE = "Assistant"
        /** Sessions are filed by goose's own project id, never by inspecting cwd -- a path is
         *  this server's layout and means nothing on anyone else's. Only the Assistant thread
         *  is special, and it is identified by title. */
        fun sessionKind(s: SessionInfo): SessionKind =
            if (s.title == ASSISTANT_TITLE) SessionKind.ASSISTANT else SessionKind.CHAT

        /** Whether a projects reply may become the persisted cache (grouse#43 cause 2).
         *  The cache holds the last NON-EMPTY list: one bad/empty reply (or the core's
         *  `Value::Null` → `"null"` shape, which parses empty) used to survive a restart
         *  and seed an empty drawer at launch. The live list still takes every reply —
         *  a Main-wire reply is authoritative, including a genuinely empty one — but an
         *  empty reply never overwrites a non-empty cache while projects are on screen.
         *  Trade-off: deleting the LAST project leaves its cache row behind, seeding a
         *  ghost card at cold start until the first reply lands; a ghost for one launch
         *  frame beats an empty drawer, and the live list corrects within seconds. */
        fun shouldPersistProjectsCache(parsed: List<ProjectInfo>, shown: List<ProjectInfo>): Boolean =
            parsed.isNotEmpty() || shown.isEmpty()

        /** The chats filed under a project — the ONE membership rule, shared by the drawer's
         *  project cards and the project details screen so the two cannot disagree. Active
         *  (non-archived) sessions whose _meta.projectId matches; the Assistant thread counts
         *  like any other chat, since the drawer always grouped it that way while the details
         *  screen silently dropped it (and listed archived chats the drawer hides). */
        fun projectChats(all: List<SessionInfo>, projectId: String?): List<SessionInfo> =
            if (projectId == null) emptyList()
            else all.filter { it.projectId == projectId && !it.archived }

        /** Drawer search (tier 1 — names, not contents). Case-insensitive, and every
         *  whitespace-separated term must land somewhere, so "feeder cam" still finds
         *  "bird-feeder cam". A blank query matches everything, which is what lets the
         *  unfiltered drawer run through here too rather than branching on "searching".
         *
         *  Chats pass [chatMatches]; project cards and endpoint cards use this directly so the
         *  grouping itself is searchable by the same rules as its chats. Message bodies are NOT
         *  searchable here — that needs a server method (tier 2); the empty-state string says so. */
        fun queryMatches(query: String, haystacks: List<String?>): Boolean {
            val q = query.trim().lowercase()
            if (q.isEmpty()) return true
            return q.split(' ').filter { it.isNotBlank() }.all { term ->
                haystacks.any { it?.contains(term, ignoreCase = true) == true }
            }
        }

        /** True when a chat should survive the drawer's search field: the title, the
         *  last-message snippet, and the group it sits under (project name for local chats,
         *  endpoint name for roam) are the three scents a human actually recalls. */
        fun chatMatches(query: String, s: SessionInfo, group: String? = null): Boolean =
            queryMatches(query, listOf(s.title, s.snippet, group))

        /** True when an endpoint card earns its place in a filtered drawer: the endpoint name
         *  matches, or at least one of its chats does. Rendered empty, a peer card is a
         *  false-negative magnet — "no results" and "that host is offline" look identical —
         *  so non-matching peers drop out entirely while a query is live. */
        fun peerMatches(query: String, peerName: String, sessions: List<SessionInfo>): Boolean =
            queryMatches(query, listOf(peerName)) ||
                sessions.any { chatMatches(query, it, peerName) }

        /** Pure translation of the core's `SessionOwner(kind, label)` into a routing
         *  decision. `kind` is the core's lowercase string (`"main"` / `"roam"`);
         *  `toString()` also keeps this working if the generated binding ever
         *  turns it into an enum. A named owner is a peer unless the kind says
         *  otherwise — a main session's label is never a routing target. */
        fun classifyOwner(kind: String?, label: String?): OwnerView {
            val k = kind.orEmpty().lowercase()
            val name = label?.takeIf { it.isNotBlank() }?.trim()
            val isPeer = when {
                k.contains("main") || k.contains("local") || k.contains("host") -> false
                k.contains("roam") || k.contains("peer") || k.contains("remote") -> true
                else -> name != null
            }
            return OwnerView(
                if (isPeer) OwnerKind.PEER else OwnerKind.MAIN,
                if (isPeer) name else null,
            )
        }

        /** The fallback when the core has no `sessionOwner` answer (older `.so`, or an
         *  id it has not seen): the `roam:` display-id namespace. UI code keeps using
         *  [roamPeer] directly for pills; routing goes through the manager's `ownerOf`. */
        fun ownerFromId(sessionId: String?): OwnerView {
            val peer = roamPeer(sessionId)
            return OwnerView(if (peer != null) OwnerKind.PEER else OwnerKind.MAIN, peer)
        }

        /** Download-state key. The event's session id and the server path identify the
         *  row; the peer namespace keeps two endpoints from sharing the same id/path. */
        fun fileKeyFor(peer: String?, sessionId: String?, path: String): String =
            "${peer ?: "main"}|${sessionId.orEmpty()}|$path"

        /** A session living on a roam peer arrives as `roam:<peer>:<remote id>` (the core's
         *  peer namespace). Local ids never carry the prefix, so it doubles as the
         *  client-side "this session is remote" signal. Returns the peer nickname, or null
         *  for a local session. */
        fun roamPeer(sessionId: String?): String? =
            sessionId?.takeIf { it.startsWith("roam:") }
                ?.removePrefix("roam:")?.substringBefore(':')?.ifBlank { null }

        /** Is an open asking for the chat this screen already shows?
         *
         *  Then the rows on screen stay. The core tracks what a client shows per chat and
         *  paints an open as the difference from it (`core/CONTRACT.md` §3.2); it only
         *  repaints in full after the client showed ANOTHER chat. For the chat still on
         *  screen the difference is nothing, so a client that clears its list first is
         *  left with none.
         *
         *  Measured 2026-12-09: send a prompt, leave the app, tap the "Grouse replied"
         *  notification. The tap opens the chat that was left on screen, and it came up
         *  with the right title and no messages. This is the most common way to reach a
         *  finished reply. */
        fun opensChatOnScreen(shown: String?, opening: String): Boolean = shown == opening

        /** The chat a MAIN-wire reconnect may resume: the one on screen, and only when this
         *  wire owns it.
         *
         *  A `roam:` id belongs to a peer — the main wire cannot resume it — and the old
         *  fallback (the last MAIN chat) was worse than useless: resuming BINDS, and binding
         *  is DISPLAYING, so a reconnect made while a peer's chat was on screen repainted the
         *  transcript with that main chat underneath the peer's header (2026-11-22: "when I
         *  leave the app and reopen it, it always opens the last non-roam chat"). Null is not
         *  "no reconnect": it means ATTACH — bring the wire up, bind nothing. */
        fun resumeTargetFor(shown: String?): String? =
            shown?.takeIf { roamPeer(it) == null }

        /** May the wire carrying [lostSessionId] release the in-flight turn?
         *
         *  Only the wire that OWNS the turn may: a drop in another chat, or on the main
         *  socket while a peer owns the turn, must leave it alone. With no recorded owner
         *  (the turn was armed but routing was not recorded), ownership falls back to the
         *  chat on screen — that is the one whose composer is stuck.
         */
        fun turnOwnerMatches(
            turnInFlightSession: String?,
            currentSession: String?,
            lostSessionId: String,
        ): Boolean = (turnInFlightSession ?: currentSession) == lostSessionId

        /** Compact status for an endpoint row.
         *
         *  The drawer row is ONE line shared with the endpoint name, and the name is the
         *  `weight(1f)` child: a Row measures unweighted children against the full width
         *  first, so an unbounded status string starves the name to zero width and the row
         *  renders with no name at all. A raw transport status ("error: roam connect:
         *  connect: transport error: connect failed: timed out") did exactly that. Every
         *  value returned here is short enough to sit beside a name; the full explanation
         *  goes to [roamStatusDetail] on its own wrapped line. */
        fun roamStatusShort(status: String?): String = shortLabel(status).let {
            // Structural guarantee, not a promise: an unrecognised status falls through
            // the `when` untouched, and the whole point of this function is that NOTHING
            // long reaches the row.
            if (it.length > ROAM_STATUS_MAX) it.take(ROAM_STATUS_MAX - 1) + "…" else it
        }

        /** Longest status text that fits beside an endpoint name on one line. */
        const val ROAM_STATUS_MAX = 20

        /** The server config keys the advisor's model comes from. The CORE reads them off
         *  whichever endpoint owns the chat when it mints a review's hidden session, so the
         *  value belongs to the server — the app only edits it. Unset means "the chat's own
         *  model", which is a DELETE, never an empty string (an empty pin would be a model
         *  id no provider has). Names mirror the core's ADVISOR_MODEL_KEY/PROVIDER_KEY. */
        const val ADVISOR_MODEL_KEY = "GROUSE_ADVISOR_MODEL"
        const val ADVISOR_PROVIDER_KEY = "GROUSE_ADVISOR_PROVIDER"

        private fun shortLabel(status: String?): String = when {
            status.isNullOrBlank() -> "offline"
            status == "ready" -> "ready"
            status == "disconnected" -> "disconnected"
            // "connecting: dialing" -> "dialing"; the phase is the useful half.
            status.startsWith("connecting") ->
                status.removePrefix("connecting").removePrefix(":").trim()
                    .ifBlank { "connecting" }
            status.startsWith("error") -> when {
                status.contains("timed out", true) || status.contains("no reply", true) -> "no reply"
                status.contains("refused", true) -> "refused"
                status.contains("invalid card", true) -> "bad card"
                // Never a bare "error": carry the transport's own reason, collapsed to
                // one line. The caller truncates it for a row; the full prose lives in
                // roamStatusDetail below and on the endpoint card.
                else -> status.removePrefix("error:").trim()
                    .replace(Regex("\\s+"), " ").ifBlank { "error" }
            }
            else -> status
        }

        /** The human explanation for an endpoint in an error state, for the wrapped line
         *  under its row. Null when there is nothing to explain (any non-error status).
         *  The transport's own prose is the last resort, not the first. */
        fun roamStatusDetail(status: String?): String? {
            if (status == null || !status.startsWith("error")) return null
            val raw = status.removePrefix("error:").trim()
            return when {
                raw.contains("timed out", true) || raw.contains("no reply", true) ->
                    "No reply from the host. Check that it accepted this device and that " +
                        "its relay is reachable."
                raw.contains("refused", true) -> "The host refused the connection."
                raw.contains("invalid card", true) ->
                    "That connection card could not be decoded — re-copy it from the host."
                raw.isBlank() -> "The connection failed."
                else -> raw
            }
        }

        /** Pure half of [ConnectionManager.providerChoices], so the filtering is testable
         *  without a Context. */
        fun providerChoices(
            inventory: List<ProviderInfo>,
            showAll: Boolean,
            current: String,
        ): List<String> {
            val base = inventory.filter { showAll || (it.configured && it.hasCredentials) }.map { it.id }
            return if (current.isNotBlank() && current !in base) base + current else base
        }

        /** Parse `_goose/unstable/providers/list` entries. Unknown fields are ignored and a
         *  malformed payload yields an empty list rather than throwing into the UI. */
        fun parseProviders(json: String): List<ProviderInfo> =
            parseProviderInventory(json) ?: emptyList()

        /** Like [parseProviders], but distinguishes a VALID empty inventory (`[]`) from a
         *  malformed/missing payload (`null`): the caller keeps its last good list on the
         *  latter and clears it on the former. */
        fun parseProviderInventory(json: String): List<ProviderInfo>? {
            val arr = try {
                Json.parseToJsonElement(json) as? JsonArray
            } catch (e: Exception) { null } ?: return null
            return arr.mapNotNull { el ->
                val o = el as? JsonObject ?: return@mapNotNull null
                val id = o["providerId"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
                ProviderInfo(
                    id = id,
                    name = o["providerName"]?.jsonPrimitive?.contentOrNull ?: id,
                    configured = o["configured"]?.jsonPrimitive?.booleanOrNull ?: false,
                    // Absent from an older core: keep the previous `configured`-only
                    // behavior rather than hiding every provider.
                    hasCredentials = o["hasCredentials"]?.jsonPrimitive?.booleanOrNull ?: true,
                    models = (o["models"] as? JsonArray).orEmpty().mapNotNull { m ->
                        // `id` is the identifier that goes in GOOSE_MODEL; `name` is a
                        // DISPLAY string ("Claude Sonnet 5 (Global)" for the id
                        // "global.anthropic.claude-sonnet-5"). Writing the name into config
                        // would set a model the server cannot resolve.
                        val o2 = m as? JsonObject
                        o2?.get("id")?.jsonPrimitive?.contentOrNull
                            ?: o2?.get("name")?.jsonPrimitive?.contentOrNull
                            ?: (m as? JsonPrimitive)?.contentOrNull
                    },
                )
            }
        }

        /** What an inventory reply does to the shown list: a valid reply (including an
         *  empty `[]`, which clears) replaces it; malformed/missing keeps the old list. */
        fun nextProviders(shown: List<ProviderInfo>, json: String): List<ProviderInfo> =
            parseProviderInventory(json) ?: shown

        /** Parse a `supported-models/list` models array. */
        fun parseModelNames(json: String): Set<String> {
            val arr = try {
                Json.parseToJsonElement(json) as? JsonArray
            } catch (e: Exception) { null } ?: return emptySet()
            return arr.mapNotNull { el ->
                when (el) {
                    is JsonPrimitive -> el.contentOrNull
                    is JsonObject -> el["id"]?.jsonPrimitive?.contentOrNull
                        ?: el["name"]?.jsonPrimitive?.contentOrNull
                    else -> null
                }
            }.toSet()
        }

        /** Whether the Config event should ask for live models: provider changed, or the
         *  previous fetch failed and the guard was cleared (grouse#93). */
        fun shouldFetchModels(provider: String, fetchedFor: String?): Boolean =
            provider.isNotBlank() && provider != fetchedFor

        /** What a live-models reply does to the shown set: only a reply for the provider
         *  still on screen replaces it; a late reply for a provider we left is ignored. */
        fun nextKnownModels(
            currentProvider: String,
            replyProvider: String,
            modelsJson: String,
            shown: Set<String>,
        ): Set<String> =
            if (replyProvider == currentProvider) parseModelNames(modelsJson) else shown

        @Volatile private var instance: ConnectionManager? = null
        fun get(context: Context): ConnectionManager =
            instance ?: synchronized(this) {
                instance ?: ConnectionManager(context.applicationContext).also { instance = it }
            }
    }
}



