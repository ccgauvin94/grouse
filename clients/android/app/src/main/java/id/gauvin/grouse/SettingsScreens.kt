// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Delete
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.InsertDriveFile
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.*
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import android.widget.Toast
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.NavController
import com.halilibo.richtext.markdown.Markdown
import com.halilibo.richtext.ui.material3.RichText
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.contentOrNull


/** A titled group of settings rows, grouped visually in a rounded card. */
@Composable
internal fun SettingsSection(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(title.uppercase(), style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(start = 6.dp, top = 22.dp, bottom = 8.dp))
    Card(
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f)),
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), content = content)
    }
}

/** A tappable settings row: label (+ optional subtitle) with a trailing chevron. */
@Composable
internal fun SettingsNavRow(label: String, subtitle: String? = null, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.bodyLarge)
            if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline)
        }
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, contentDescription = null,
            tint = MaterialTheme.colorScheme.outline)
    }
}

/** Explanatory caption under a setting. */
@Composable
internal fun SettingCaption(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline,
        modifier = Modifier.padding(bottom = 2.dp))
}

/** A label + trailing switch row. */
@Composable
internal fun SettingsSwitchRow(
    label: String,
    checked: Boolean,
    enabled: Boolean = true,
    onChange: (Boolean) -> Unit,
) {
    Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), color = if (enabled) MaterialTheme.colorScheme.onSurface
            else MaterialTheme.colorScheme.outline)
        Switch(checked = checked, onCheckedChange = onChange, enabled = enabled)
    }
}


/** Expandable per-extension tool list, shared by Settings (global default, writes config.yaml) and
 *  the in-chat sheet (this session only). `onSave` is the only difference between the two.
 *
 *  The full catalogue is not directly queryable -- goose reports only ALLOWED tools -- so expanding
 *  triggers ConnectionManager.discoverTools, which briefly runs the extension unfiltered in this
 *  session to read the whole set. That is why the list can take a moment to populate the first time,
 *  and why it is cached afterwards. */
@Composable
fun ToolList(cm: ConnectionManager, e: ExtInfo, active: Set<String>,
             onExpand: (() -> Unit)? = null, canDiscover: Boolean = cm.canDiscoverTools,
             onSave: (Set<String>) -> Unit) {
    // Only mcp-backed extensions namespace their tools as `name__tool`, so only those can be mapped
    // back to an owner. Builtins (developer -> shell/edit/tree, summon -> delegate) cannot be, and
    // rendering a row for them showed a permanent "0 tools" that opened onto nothing.
    if (!cm.toolsAttributable(e)) return
    var open by remember { mutableStateOf(false) }
    val catalog = cm.catalogOf(e)
    // The echo lives on its OWN key. It used to be `remember(e.name, active)`, which meant any
    // re-list that recomputed `active` rebuilt the state — so the box you had just unticked was
    // overwritten by the server's (still stale) copy and appeared to flip itself back. The write
    // was always landing; the UI was erasing the evidence.
    var sel by remember(e.name) { mutableStateOf(active) }
    // What we last asked the server for. While it is set we are waiting for the server to agree,
    // and a re-list carrying anything else is by definition behind us — adopt only the matching
    // value, which is the proof the write took effect.
    var pending by remember(e.name) { mutableStateOf<Set<String>?>(null) }
    LaunchedEffect(active) {
        val want = pending
        if (want == null) sel = active else if (want == active) { pending = null; sel = active }
    }

    Row(Modifier.fillMaxWidth().clickable {
            open = !open
            if (open) (onExpand ?: { cm.discoverTools(e) })()
        }.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(if (open) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
            contentDescription = if (open) "hide tools" else "show tools")
        Spacer(Modifier.width(6.dp))
        Text(
            when {
                catalog != null -> "${sel.size} of ${catalog.size} tools"
                active.isNotEmpty() -> "${active.size} tools"
                else -> "tools"     // list not back yet — don't claim zero
            },
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.outline,
        )
    }
    if (open) {
        if (catalog.isNullOrEmpty()) {
            // Three different things used to render as one permanent "reading tool list…":
            // genuinely fetching, fetched and found nothing, and — the common one in Settings —
            // discovery that can never run because no chat is open. Say which.
            Text(
                when {
                    catalog != null -> "no tools reported"
                    !canDiscover -> "open a chat to list this extension's tools"
                    else -> "reading tool list…"
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline,
                modifier = Modifier.padding(start = 30.dp, bottom = 6.dp))
        } else {
            Column(Modifier.padding(start = 30.dp, bottom = 8.dp)) {
                catalog.sorted().forEach { t ->
                    Row(Modifier.fillMaxWidth().padding(vertical = 1.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Text(t, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                        Checkbox(checked = t in sel, onCheckedChange = { on ->
                            sel = if (on) sel + t else sel - t
                            pending = sel      // hold the echo until the server confirms it
                            onSave(sel)
                        })
                    }
                }
            }
        }
    }
}

/** Unwrap the hosting Activity from a Compose context (needed for the UnifiedPush distributor picker). */
private fun Context.findActivity(): android.app.Activity? {
    var c = this
    while (c is android.content.ContextWrapper) { if (c is android.app.Activity) return c; c = c.baseContext }
    return null
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(cm: ConnectionManager, nav: NavController, onOpenDrawer: () -> Unit) {
    val ctx = LocalContext.current
    val gooseAvailable = cm.mainCapabilities?.gooseSupport == true
    Scaffold(topBar = {
        TopAppBar(
            title = { Text(stringResource(R.string.settings)) },
            navigationIcon = {
                IconButton(onClick = onOpenDrawer) { Icon(Icons.Filled.Menu, contentDescription = "menu") }
            }
        )
    }) { pad ->
        Column(Modifier.padding(pad).padding(horizontal = 16.dp).fillMaxSize()
            .verticalScroll(rememberScrollState())) {

            // Server-side settings (the Dev section's advisor pin among them) are values the
            // box holds; read them on open so those rows report truth before anything is
            // tapped. Nothing here needs a chat open — a failed read just leaves them blank.
            LaunchedEffect(gooseAvailable) { if (gooseAvailable) cm.loadServerConfig() }

            // Status header: connection + current model at a glance.
            Spacer(Modifier.height(4.dp))
            run {
                val model = cm.config.value.firstOrNull { it.id == "model" }?.currentValue
                    ?.takeIf { it.isNotBlank() && it != "current" } ?: "—"
                val isOnline = cm.online.value
                Card(shape = RoundedCornerShape(16.dp)) {
                    Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(if (isOnline) Icons.Filled.Check else Icons.Filled.Close, contentDescription = null,
                            tint = if (isOnline) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error)
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f)) {
                            Text(if (isOnline) "Connected" else cm.status.value.replaceFirstChar { it.uppercase() },
                                style = MaterialTheme.typography.titleSmall)
                            Text("${cm.store.host}:${cm.store.port}  ·  $model",
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline)
                        }
                        if (!isOnline) TextButton(onClick = { cm.connectSaved() }) { Text(stringResource(R.string.connect)) }
                    }
                }
            }

            SettingsSection("Server") {
                SettingsNavRow("Instance", "${cm.store.host}:${cm.store.port}" +
                    if (cm.online.value) "  ·  connected" else "  ·  offline") {
                    nav.navigate("instance")
                }
                if (gooseAvailable) {
                    SettingsNavRow("Tools", "Extensions and the tools they expose") {
                        nav.navigate("extensions")
                    }
                    SettingsNavRow(stringResource(R.string.goose_config),
                        stringResource(R.string.goose_config_subtitle)) {
                        nav.navigate("goose_config")
                    }
                }
            }

            // Picker noise control. The inventory (and the configured flag) comes from the
            // server's providers/list; the pickers already filter on it, this is the switch
            // that lets you see the whole catalog when hunting for something unconfigured.
            if (gooseAvailable) SettingsSection("Providers") {
                var configuredOnly by remember { mutableStateOf(!cm.showAllProviders.value) }
                SettingsSwitchRow("Show configured providers only", configuredOnly) { on ->
                    configuredOnly = on
                    cm.setShowAllProviders(!on)
                }
                SettingCaption("Hides the rest of goose's catalog from the provider pickers. " +
                    "The current pick is always shown, configured or not.")
            }

            SettingsSection("Notifications") {
                var pushOn by remember { mutableStateOf(cm.store.pushEnabled) }
                SettingsSwitchRow("Push Notifications", pushOn,
                    enabled = gooseAvailable && cm.features.value && cm.grouseToolsEnabled.value) { on ->
                    pushOn = on
                    val act = ctx.findActivity()
                    if (on && act != null) Push.enable(act) else Push.disable(ctx)
                }
                SettingCaption("Receive server-pushed notifications and alerts through a Unified Push distributor.")
                val endpoint = cm.store.pushEndpoint
                if (pushOn && endpoint.isNotBlank()) {
                    Text("Endpoint ID", style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 8.dp))
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant,
                        modifier = Modifier.fillMaxWidth().padding(top = 4.dp)
                    ) {
                        SelectionContainer {
                            Text(endpoint, style = MaterialTheme.typography.bodySmall.copy(
                                fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace),
                                modifier = Modifier.padding(12.dp))
                        }
                    }
                } else if (pushOn) {
                    SettingCaption("Waiting for the distributor to issue an endpoint…")
                }
            }
            SettingsSection("Appearance") {
                SettingsSwitchRow("Dynamic Color", cm.dynamicColor.value) { cm.setDynamicColor(it) }
                SettingCaption("Off uses the built-in goose-green palette.")
            }

            SettingsSection("Security") {
                // Recomputed each recomposition (NOT remembered) so enrolling a biometric while the
                // screen is open reflects immediately. Only affects the caption, not the toggle.
                val bioAvailable = ctx.findActivity()
                    ?.let { it is androidx.fragment.app.FragmentActivity && Biometric.available(it) } ?: false
                var bioLock by remember { mutableStateOf(cm.store.biometricLock) }
                SettingsSwitchRow("Biometric Lock", bioLock) { on ->
                    bioLock = on; cm.store.biometricLock = on
                }
                SettingCaption("Off by default. When on, opening the app (or reconnecting with the " +
                    "saved key) needs your enrolled fingerprint or face; takes effect next launch." +
                    if (!bioAvailable) " (No strong biometric is enrolled on this device yet, so it " +
                        "won't engage until you add one.)" else "")
            }

            // THE BOUNDARY. Everything here is something grouse adds on top of stock goose
            // (docs/NON_STANDARD.md): the assistant stack, the advisor, tool-run labels, push,
            // and the grouse session tags. Off, the app is a plain goose client — the core
            // refuses those calls and the entry points disappear, so a server that is just
            // `goose serve` is never asked for anything it cannot answer.
            var grouseToolsInstall by remember { mutableStateOf(false) }
            if (gooseAvailable) SettingsSection("Grouse features") {
                SettingsSwitchRow("Grouse features", cm.features.value) { on ->
                    cm.setFeatures(on)
                }
                SettingCaption("Everything this app adds that stock goose does not have. " +
                    "Off leaves a plain goose client: chat, recipes, tools and the config " +
                    "editor all keep working, and none of the extra server calls are made.")
                SettingsSwitchRow("Grouse tools (files, push, My Day)", cm.grouseToolsEnabled.value,
                    enabled = cm.features.value) { on ->
                    cm.setGrouseToolsEnabled(on)
                }
                SettingCaption("The versioned grouse-tools MCP contract. Off refuses file " +
                    "transfer and Grouse tool calls, unregisters push, and hides My Day. " +
                    "Attachments are never silently dropped.")
                SettingsNavRow("Install grouse-tools", "stdio one-click or streamable HTTP") {
                    grouseToolsInstall = true
                }
                SettingsSwitchRow("Project memory and instructions", cm.projectsEnabled.value,
                    enabled = cm.features.value && cm.grouseToolsEnabled.value) { on ->
                    cm.setProjectsEnabled(on)
                }
                SettingCaption("Project-scoped memory and versioned instructions, independent of " +
                    "working directories. Off preserves legacy Goose projects.")
                // Sub-switch: the operator's assistant stack (assistant-state, threads).
                SettingsSwitchRow("Assistant (My Day and threads)", cm.assistantEnabled.value,
                    enabled = cm.features.value && cm.grouseToolsEnabled.value) { on ->
                    cm.setAssistantEnabled(on)
                }
                SettingCaption("My Day, per-area thread chats and the Assistant chat. Needs " +
                    "grouse-tools with the assistant-state backend on the goose host.")
            }
            if (grouseToolsInstall && gooseAvailable) {
                GrouseToolsInstallDialog(cm) { grouseToolsInstall = false }
            }

            // Features still finding their shape, grouped so "this may move" is stated once
            // instead of as a caption on each. Both are off unless turned on, and each one
            // changes what the app surfaces (a Roam tab for pairing with `goose serve --roam`).
            SettingsSection("Experimental") {
                var roamOn by remember { mutableStateOf(cm.store.roamEnabled) }
                SettingsSwitchRow("Enable Roam", roamOn) { on ->
                    roamOn = on; cm.store.roamEnabled = on
                }
                SettingCaption("Shows the Roam tab and enables pairing with a goose serve --roam host.")
                if (gooseAvailable) {
                    // A run of tool calls reads as a few labelled steps instead of a wall of
                    // "2 tool calls". Costs one small inference per turn, on a hidden session.
                    var runSummaries by remember { mutableStateOf(cm.store.runSummaries) }
                    SettingsSwitchRow("Summarize tool runs", runSummaries) { on ->
                        runSummaries = on; cm.setRunSummaries(on)
                    }
                    SettingCaption("Labels each run of tool calls with a short line written by the " +
                        "model, instead of a bare call count.")
                }

                // Attached images are downscaled once in the core (1600 px long edge)
                // instead of re-sending megabytes of camera-JPEG base64 every turn.
                var rescaleImages by remember { mutableStateOf(cm.store.rescaleImages) }
                SettingsSwitchRow("Rescale attached images", rescaleImages) { on ->
                    rescaleImages = on; cm.setRescaleImages(on)
                }
                SettingCaption("Shrinks photos and screenshots to a generous edge " +
                    "before sending — same picture to the model, ~10x fewer bytes. " +
                    "Off sends the original pixels.")
                // Debug surface: the core's turn log (long-press the chat title) and the
                // live turn state under the typing indicator. Both show internal state
                // rather than conversation, so they are opt-in and off by default.
                var debugTools by remember { mutableStateOf(cm.store.debugTools) }
                SettingsSwitchRow("Developer diagnostics", debugTools) { on ->
                    debugTools = on; cm.setDebugTools(on)
                }
                SettingCaption("Long-press the chat title for the core's turn log, and show " +
                    "turn state while a reply is being generated.")
            }

            // Dev sessions have their own settings home, separate from chat: what makes a
            // chat "dev" is a mode tag, and its features (plan mode today, an advisor and a
            // changes panel next) are per-chat toggles that will want defaults. Empty on
            // purpose — the section exists so those land here rather than in the chat.
            var advisorSheet by remember { mutableStateOf(false) }
            if (gooseAvailable) SettingsSection("Dev") {
                // GLOBAL, not per chat: "my dev chats get a second opinion" is how you
                // work, not a property of one conversation. Off until asked for, because
                // each review costs one extra inference per turn.
                var advisorOn by remember { mutableStateOf(cm.store.advisor) }
                SettingsSwitchRow("Review each dev turn with an advisor", advisorOn) { on ->
                    advisorOn = on; cm.setAdvisor(on)
                }
                SettingCaption("After every dev turn, a second model call reviews it and " +
                    "posts a note above the composer.")
                // The pin is SERVER config (two keys read by the core when it mints the
                // review's hidden session), so this row reports what the box holds rather
                // than an app-side preference. Blank means the chat's own model.
                SettingsNavRow(
                    label = "Advisor model",
                    subtitle = advisorModelLabel(cm.advisorProvider.value, cm.advisorModel.value),
                ) { advisorSheet = true }
                SettingCaption("Which model writes the review. This row is for every endpoint " +
                    "at once; each Roam endpoint can pin its own under its endpoint page.")
            }
            if (advisorSheet && gooseAvailable) AdvisorModelSheet(cm, peer = null) { advisorSheet = false }

            Spacer(Modifier.height(24.dp))
        }
    }
}

/** Install the versioned server contract without relying on a laptop-local deeplink. */
@Composable
internal fun GrouseToolsInstallDialog(cm: ConnectionManager, onDismiss: () -> Unit) {
    val ctx = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val http = """
        Streamable HTTP — one process for every session (recommended for a server)

        1. From the Grouse checkout, build and run server/grouse-tools on the
           same podman network as goose:
             podman build -t localhost/grouse-tools:latest \
               -f server/grouse-tools/Containerfile server/grouse-tools
           See server/grouse-tools/.env.example for attachments, ACP,
           assistant-state and push configuration.

        2. Add ONE extension named grouse-tools to goose's config.yaml:
             extensions:
               grouse-tools:
                 type: streamable_http
                 uri: http://grouse-tools:8770/mcp
                 enabled: true
                 timeout: 300

        3. Restart goose and open a NEW chat. Existing sessions keep their
           original extension list. The URL must be reachable from goose,
           not from this phone.
    """.trimIndent()

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Install grouse-tools") },
        text = {
            Column(Modifier.heightIn(max = 460.dp).verticalScroll(rememberScrollState())) {
                Text("One extension, one namespace: grouse-tools__*. The client and server " +
                    "use the same Grouse release version and a separate contract version.")
                Spacer(Modifier.height(12.dp))
                Button(
                    onClick = {
                        cm.installGrouseToolsStdio()
                        Toast.makeText(ctx, "Install requested — open a new chat when it finishes",
                            Toast.LENGTH_LONG).show()
                        onDismiss()
                    },
                    enabled = cm.online.value && !cm.extensionsBusy.value,
                    modifier = Modifier.fillMaxWidth(),
                ) { Text("Install stdio on this Goose server") }
                Spacer(Modifier.height(6.dp))
                SettingCaption("Uses /usr/bin/env uvx on the connected server and pins this " +
                    "client's release tag. The server needs uvx on PATH and access to GitHub. " +
                    "One stdio child is spawned per session; use HTTP on a busy server.")
                HorizontalDivider(Modifier.padding(vertical = 14.dp))
                Text(http, style = MaterialTheme.typography.bodySmall,
                    fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace)
                Spacer(Modifier.height(10.dp))
                OutlinedButton(onClick = { clipboard.setText(AnnotatedString(http)) },
                    modifier = Modifier.fillMaxWidth()) { Text("Copy HTTP instructions") }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Close") } },
    )
}

// ---- Advisor model (gh #49) --------------------------------------------------

/** "provider · model", or the unset state in words. Shared by the global row and the
 *  per-endpoint one so both scopes describe the same two server keys the same way. */
internal fun advisorModelLabel(provider: String, model: String): String = buildList {
    if (provider.isNotBlank()) add(provider)
    if (model.isNotBlank()) add(model)
}.joinToString(" · ").ifBlank { "Chat's model" }

/** The advisor's model is SERVER config, not an app preference: the core reads
 *  `GROUSE_ADVISOR_MODEL`/`GROUSE_ADVISOR_PROVIDER` from the config of the endpoint that
 *  owns the chat, at the moment it mints the review's hidden session. So the pin takes
 *  effect on the next review with no reconnect, and unset (a DELETED key, never "") means
 *  "the chat's own model".
 *
 *  [peer] null = the main server (Settings → Dev), whose provider inventory we do fetch,
 *  so that scope can offer the catalog as chips. A roam endpoint's inventory is NOT fetched
 *  here — there is no provider-list call addressed to a peer — so its scope is two text
 *  fields, seeded from the peer's own keys. A write needs the endpoint live: config/upsert
 *  routed to an offline peer answers on_error and writes nothing, so the fields stay
 *  disabled rather than letting Save appear to work.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AdvisorModelSheet(cm: ConnectionManager, peer: String?, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        if (peer == null) AdvisorModelGlobal(cm, onDismiss)
        else AdvisorModelEndpoint(cm, peer, onDismiss)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AdvisorModelGlobal(cm: ConnectionManager, onDismiss: () -> Unit) {
    LaunchedEffect(Unit) { cm.refreshProviders() }
    var showCustom by remember { mutableStateOf(false) }
    // The same split as the endpoint sheet: `chosen` is what the user tapped and is always
    // kept visible; the pin and the default are only used when the setting allows them.
    var chosen by remember { mutableStateOf("") }
    val usable = cm.providerChoices("")
    val selectedProvider = chosen.ifBlank {
        cm.advisorProvider.value.takeIf { it in usable } ?: usable.firstOrNull().orEmpty()
    }
    val pinned = cm.advisorModel.value
    val models = cm.modelsFor(selectedProvider).distinct()

    Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
        Text("Advisor model", style = MaterialTheme.typography.titleLarge)
        Text(
            advisorModelLabel(cm.advisorProvider.value, cm.advisorModel.value),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 2.dp),
        )
        Spacer(Modifier.height(12.dp))

        // "Server default" is a DELETE, not a value, so it is its own row rather than a chip
        // or a blank model id (an empty model id is a name no provider has).
        Row(
            Modifier.fillMaxWidth().clickable {
                cm.clearAdvisorModel(); onDismiss()
            }.padding(vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Filled.Delete, contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
            Column {
                Text("Server default", style = MaterialTheme.typography.bodyLarge)
                Text("Use the chat's own model",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        HorizontalDivider(Modifier.padding(vertical = 6.dp))

        if (cm.providers.value.isEmpty()) {
            Text("Reading providers…", style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline)
        } else {
            // Same source as every other provider picker: `providerChoices("")` is the
            // app's "show providers I have not set up" setting applied to the inventory.
            // Only the USER's pick may override it — a pin or a derived default that the
            // setting hides stays hidden (grouse#49).
            val visible = usable.toSet() + listOfNotNull(chosen.takeIf { it.isNotBlank() })
            Row(
                Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                cm.providers.value.filter { it.id in visible }.forEach { p ->
                    FilterChip(
                        selected = p.id == selectedProvider,
                        onClick = { chosen = p.id },
                        label = { Text(p.name) },
                    )
                }
            }
            Spacer(Modifier.height(8.dp))
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 380.dp)) {
                items(models, key = { it }) { m ->
                    Row(
                        Modifier.fillMaxWidth().clickable {
                            cm.setAdvisorModel(selectedProvider, m); onDismiss()
                        }.padding(vertical = 10.dp, horizontal = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(m, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (m == pinned) Icon(Icons.Filled.Check, contentDescription = "current",
                            tint = MaterialTheme.colorScheme.primary)
                    }
                }
                if (models.isEmpty()) item(key = "empty") {
                    Text(
                        if (selectedProvider.isBlank()) "Pick a provider to see its models"
                        else "No models reported for this provider",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.outline,
                        modifier = Modifier.padding(vertical = 12.dp),
                    )
                }
                // The escape hatch, same shape as the chat model picker's: an id the
                // inventory does not carry (a model this endpoint has but goose has not
                // listed yet) still has to be pinnable.
                item(key = "custom") {
                    Row(
                        Modifier.fillMaxWidth().clickable { showCustom = true }
                            .padding(vertical = 10.dp, horizontal = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(Icons.Filled.Add, contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(10.dp))
                        Text("Custom model…", style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }

    if (showCustom) CustomModelDialog(
        initial = pinned,
        onConfirm = { v ->
            showCustom = false
            if (v.isNotBlank()) { cm.setAdvisorModel(selectedProvider, v); onDismiss() }
        },
        onDismiss = { showCustom = false },
    )
}

@Composable
private fun AdvisorModelEndpoint(cm: ConnectionManager, peer: String, onDismiss: () -> Unit) {
    val ready = cm.roamStatus[peer] == "ready"
    // The endpoint's OWN catalog, not Main's: the whole point is that this box may run a
    // different provider with different models. Read the pin and the inventory as the sheet
    // opens (and again if it connects while open).
    LaunchedEffect(peer, ready) {
        if (ready) {
            cm.readAdvisorFor(peer)
            cm.loadAdvisorProvidersFor(peer)
        }
    }

    val pinned = cm.advisorFor(peer)
    // What the user TAPPED in this sheet. Distinct from the saved pin on purpose: a value
    // the user just chose must never vanish under them (the escape hatch every picker here
    // has), while a derived default or a stale pin must not reappear as if it were usable —
    // that is the setting's whole point.
    var chosen by remember(peer) { mutableStateOf("") }
    // The free-text path's provider, seeded from the pin (a save that leaves it alone must
    // not wipe the value) and only drawn when there is nothing to choose.
    var typedProvider by remember(peer) { mutableStateOf(pinned.first) }
    // The free-text fallback's model field (only drawn when there is nothing to choose),
    // kept in step with the read until the user types.
    var parkedModel by remember(peer) { mutableStateOf(pinned.second) }
    var typed by remember(peer) { mutableStateOf(false) }
    val landed = cm.advisorFor(peer)
    LaunchedEffect(landed) {
        if (!typed) { typedProvider = landed.first; parkedModel = landed.second }
    }

    val inventory = cm.peerProviders[peer].orEmpty()
    // `configured` on an endpoint means "THIS box has the provider set up", so the app's
    // setting applies unchanged. The empty `current` asks for the usable set only; the
    // user's own pick is added below, never the pin or a fallback.
    val usable = ConnectionManager.providerChoices(inventory, cm.showAllProviders.value, "")
    // Which provider's models to show: what the user picked, else the pin IF it is usable
    // here, else the first usable one. Never a provider the setting hides.
    val selected = chosen.ifBlank {
        landed.first.takeIf { it in usable } ?: usable.firstOrNull().orEmpty()
    }
    val models = inventory.firstOrNull { it.id == selected }?.models.orEmpty()
    val chipProviders = inventory.filter {
        it.id in usable || (chosen.isNotBlank() && it.id == chosen)
    }
    var showCustom by remember(peer) { mutableStateOf(false) }

    Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
        Text("Advisor model", style = MaterialTheme.typography.titleLarge)
        Text(
            "$peer · ${advisorModelLabel(landed.first, landed.second)}",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 2.dp),
        )
        Spacer(Modifier.height(12.dp))
        if (!ready) {
            Text("Connect to this endpoint to change its advisor model — the pin is written " +
                "to the endpoint itself, not to this phone.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline,
                modifier = Modifier.padding(bottom = 8.dp))
        }

        // "Server default" is a DELETE, not a value (an empty model id is a name no provider
        // has), so it is its own row rather than a blank entry in the list.
        Row(
            Modifier.fillMaxWidth().clickable(enabled = ready) {
                cm.clearAdvisorFor(peer); onDismiss()
            }.padding(vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Filled.Delete, contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
            Column {
                Text("Server default", style = MaterialTheme.typography.bodyLarge)
                Text("Use this endpoint's chat model",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        HorizontalDivider(Modifier.padding(vertical = 6.dp))

        when {
            !ready -> Unit
            chipProviders.isEmpty() -> {
                // Nothing to offer as a chip: the inventory is still arriving (or the
                // endpoint's goose predates `providers/list`), or the app is hiding the
                // providers it has not set up and this box has set none up. Free text keeps
                // the setting usable instead of a dead end.
                Text("No providers to choose from here — type one instead.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline,
                    modifier = Modifier.padding(bottom = 8.dp))
                OutlinedTextField(
                    value = typedProvider, onValueChange = { typedProvider = it; typed = true },
                    singleLine = true, label = { Text("Provider (optional)") },
                    placeholder = { Text("e.g. openai") },
                    modifier = Modifier.fillMaxWidth(),
                )
                Spacer(Modifier.height(8.dp))
                OutlinedTextField(
                    value = parkedModel, onValueChange = { parkedModel = it; typed = true },
                    singleLine = true, label = { Text("Model") },
                    placeholder = { Text("e.g. gpt-5") },
                    modifier = Modifier.fillMaxWidth(),
                )
                Spacer(Modifier.height(12.dp))
                Button(onClick = {
                    cm.setAdvisorFor(peer, typedProvider.trim(), parkedModel.trim()); onDismiss()
                }) { Text("Save") }
            }
            else -> {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    chipProviders.forEach { p ->
                        FilterChip(
                            selected = p.id == selected,
                            onClick = { chosen = p.id },
                            // With `showAll` on, mark the ones this box cannot use yet;
                            // with it off they are already filtered out.
                            label = { Text(if (p.configured) p.name else "${p.name} (not set up)") },
                        )
                    }
                }
                Spacer(Modifier.height(8.dp))
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 380.dp)) {
                    items(models.distinct(), key = { it }) { m ->
                        Row(
                            Modifier.fillMaxWidth().clickable {
                                cm.setAdvisorFor(peer, selected, m); onDismiss()
                            }.padding(vertical = 10.dp, horizontal = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(m, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (m == landed.second) Icon(Icons.Filled.Check,
                                contentDescription = "current",
                                tint = MaterialTheme.colorScheme.primary)
                        }
                    }
                    if (models.isEmpty()) item(key = "empty") {
                        Text("No models reported for this provider",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.outline,
                            modifier = Modifier.padding(vertical = 12.dp))
                    }
                    // An id the endpoint's catalog does not carry (a fresh local model, a
                    // provider it cannot list) still has to be pinnable.
                    item(key = "custom") {
                        Row(
                            Modifier.fillMaxWidth().clickable { showCustom = true }
                                .padding(vertical = 10.dp, horizontal = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(Icons.Filled.Add, contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(10.dp))
                            Text("Custom model…", style = MaterialTheme.typography.bodyLarge)
                        }
                    }
                }
            }
        }
    }

    if (showCustom) CustomModelDialog(
        initial = landed.second,
        onConfirm = { v ->
            showCustom = false
            if (v.isNotBlank()) { cm.setAdvisorFor(peer, selected, v); onDismiss() }
        },
        onDismiss = { showCustom = false },
    )
}


// ---- Extensions -------------------------------------------------------------

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ExtensionsScreen(cm: ConnectionManager, nav: NavController) {
    LaunchedEffect(cm.mainCapabilities?.gooseSupport) {
        if (cm.mainCapabilities?.gooseSupport == true) cm.loadExtensions()
    }
    Scaffold(topBar = {
        TopAppBar(
            title = { Text(stringResource(R.string.tools)) },
            navigationIcon = {
                IconButton(onClick = { nav.popBackStack() }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "back")
                }
            },
            actions = {
                if (cm.extensionsBusy.value)
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                Spacer(Modifier.width(12.dp))
            }
        )
    }) { pad ->
        Column(Modifier.padding(pad).fillMaxSize()) {
            Text(stringResource(R.string.extensions_note),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline,
                modifier = Modifier.padding(16.dp))
            LazyColumn(Modifier.fillMaxSize()) {
                items(cm.extensions.value) { e ->
                    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).padding(end = 12.dp)) {
                            Text(e.name, style = MaterialTheme.typography.bodyLarge)
                            if (e.description.isNotBlank())
                                Text(e.description, style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.outline, maxLines = 2)
                        }
                        Switch(checked = e.enabled, enabled = !cm.extensionsBusy.value,
                            onCheckedChange = { cm.toggleExtension(e, it) })
                    }
                    if (e.enabled) Box(Modifier.padding(horizontal = 16.dp)) {
                        // Seed a GLOBAL default from global state only. The saved allowlist is the
                        // answer when there is one; goose OMITS the field to mean "all tools", so
                        // the full catalogue stands in. The old last-resort fallback was the current
                        // SESSION's tool set -- a different scope entirely, empty for builtin and
                        // platform extensions (their tools are not `ext__tool` prefixed), so the
                        // row rendered a session's truth while writing a global default.
                        val saved = (e.raw["available_tools"] as? JsonArray)
                            ?.mapNotNull { it.jsonPrimitive.contentOrNull }?.toSet().orEmpty()
                        val active = if (saved.isEmpty()) cm.catalogOf(e)?.toSet().orEmpty() else saved
                        ToolList(
                            cm, e, active,
                            onExpand = { cm.discoverDefaultTools(e) },
                            canDiscover = cm.canDiscoverMainTools,
                        ) {
                            cm.setDefaultTools(e, it)   // config.yaml; applies to new chats
                        }
                    }
                    HorizontalDivider()
                }
                if (cm.extensions.value.isEmpty() && !cm.extensionsBusy.value) item {
                    Text(stringResource(R.string.couldnt_load_extensions),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.padding(16.dp))
                }
            }
        }
    }
}

// ---- Model pickers ----------------------------------------------------------

/** The model picker — LIST-FIRST, one screen, nothing hidden behind a dropdown.
 *
 *  The old shape was a form: a full-width Provider dropdown stacked over a Model dropdown,
 *  so the sheet could not answer "what am I on?" until both fields were read, and the
 *  provider list — the thing that explains why the model list looks the way it does — was
 *  a drill-down you had to open to even see. Now the header states the current
 *  provider · model, the providers are one horizontally-scrolling chip row (every provider
 *  visible, one tap each), and the body is the list itself: searchable, current model
 *  pinned, checkmark on the live value. Typing is the fast path — one field over the whole
 *  list beats narrowing provider-then-model.
 *
 *  Two data facts shape the list. (1) goose sends the MODEL choices for the provider that
 *  is ACTIVE only (the model list is provider-scoped: LocalAI and OpenRouter never mix),
 *  so there is no cross-provider model inventory — the search deliberately
 *  covers every model the sheet holds instead of inventing a merged catalog. (2) A
 *  provider chip therefore does what the old Provider dropdown did: it PICKS that provider
 *  (`onPick("provider", …)`, a config write the server answers with that provider's models)
 *  and the sheet stays open across it. "All" means "don't narrow" and is the default; the
 *  rows are one provider's either way. A row's second line is the provider that produced
 *  it — never a context window or any other attribute this payload does not carry.
 *
 *  Effort (model-dependent: goose sends `thinking_effort` only for models with extended
 *  thinking, and the list may legitimately be just ["off"]) is a segmented row at the
 *  bottom, which is a one-tap knob for the 2–5 values it really has.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelSheet(
    options: List<ConfigOption>,
    providers: List<String>,
    knownModels: Set<String>,
    onPick: (String, String) -> Unit,
    onDismiss: () -> Unit,
    /** Ask the server for the provider inventory as the sheet opens. It is routed to the chat
     *  on screen's owner, so a peer chat gets the peer's list instead of the old main-only
     *  refresh (which made a roam chat offer exactly one provider — 2026-12-04). */
    onRefresh: () -> Unit = {},
) {
    LaunchedEffect(Unit) { onRefresh() }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        var query by rememberSaveable { mutableStateOf("") }
        // "" = All (no narrowing). A specific id also asks the server for that provider.
        var providerFilter by rememberSaveable { mutableStateOf("") }
        var showCustomDialog by remember { mutableStateOf(false) }

        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
            val byId = options.associateBy { it.id }
            val providerOpt = byId["provider"]
            val modelOpt = byId["model"]
            val effortOpt = byId["thinking_effort"]
            val booleanOptions = options.filter { it.isBoolean() }
            val activeProvider = providerOpt?.currentValue.orEmpty()
            fun providerLabelOf(id: String) =
                providerOpt?.choices?.firstOrNull { it.value == id }?.label ?: id
            fun modelLabelOf(v: String) = modelOpt?.choices?.firstOrNull { it.value == v }?.label ?: v
            fun matchesQuery(label: String, value: String) =
                query.isBlank() || label.contains(query, ignoreCase = true) ||
                    value.contains(query, ignoreCase = true)

            Text(stringResource(R.string.model_title), style = MaterialTheme.typography.titleLarge)
            // The answer before any tap: current provider · current model. ("current" is the
            // legacy literal goose used to accept; it never was a model id — see CustomModelDialog.)
            val currentValue = modelOpt?.currentValue.orEmpty()
            val currentDescriptor = buildList {
                if (activeProvider.isNotBlank()) add(providerLabelOf(activeProvider))
                if (currentValue.isNotBlank()) add(
                    if (currentValue == "current") "Provider default" else modelLabelOf(currentValue)
                )
            }.joinToString(" · ")
            if (currentDescriptor.isNotBlank()) Text(
                currentDescriptor, style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
            Spacer(Modifier.height(12.dp))

            if (options.isEmpty()) {
                Text(stringResource(R.string.loading_model_options), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline)
            } else {
                OutlinedTextField(
                    value = query, onValueChange = { query = it }, singleLine = true,
                    leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                    placeholder = { Text("Search models") },
                    modifier = Modifier.fillMaxWidth(),
                )
                Spacer(Modifier.height(8.dp))
                // Providers as chips, from ConnectionManager.providerChoices() (the single
                // shared source honoring showAllProviders, A-10) — never re-derived here.
                // Fallback to the option's own values keeps an older server usable.
                val providerIds = if (providers.isNotEmpty()) providers
                    else providerOpt?.choices?.map { it.value }.orEmpty()
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = providerFilter.isEmpty(),
                        onClick = { providerFilter = "" },
                        label = { Text("All") },
                    )
                    providerIds.forEach { id ->
                        FilterChip(
                            selected = providerFilter == id,
                            onClick = {
                                providerFilter = id
                                // Only the active provider's models are in hand; asking for
                                // another IS a provider pick (config write, server re-answers
                                // with that provider's list). Same provider: just narrow.
                                if (id != activeProvider) onPick("provider", id)
                            },
                            label = { Text(providerLabelOf(id)) },
                        )
                    }
                }
                Spacer(Modifier.height(8.dp))

                if (modelOpt == null) {
                    Text(stringResource(R.string.loading_model_options), style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.outline)
                } else {
                    // A chip tap on another provider is a config write that the server
                    // answers with that provider's models. Until it lands, the rows below
                    // are still the OLD provider's — labelled with the old provider, so
                    // they are not a lie, but flag the pending switch rather than blanking
                    // the list (a failed pick must not leave an empty sheet).
                    if (providerFilter.isNotEmpty() && providerFilter != activeProvider) Text(
                        stringResource(R.string.loading_model_options),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.outline,
                        modifier = Modifier.padding(bottom = 4.dp),
                    )
                    val rows = buildList {
                        addAll(modelOpt.choices.map { ModelRow(it.value, it.label, hasProvider = true) })
                        // Live-fetched ids the catalog does not feature: plain rows, name only.
                        val featured = modelOpt.choices.map { it.value }.toSet()
                        knownModels.filter { it !in featured }.sorted().forEach {
                            add(ModelRow(it, it, hasProvider = false))
                        }
                    }.distinctBy { it.value }.filter { matchesQuery(it.label, it.value) }
                    // Pin the live value first — but only when it survives the filter, and
                    // synthesise it when it is a custom id the list does not carry, so the
                    // checkmark is always visible while it matches.
                    val pinned = currentValue.takeIf { it.isNotBlank() && it != "current" }
                        ?.let { cv ->
                            rows.firstOrNull { it.value == cv } ?: ModelRow(cv, modelLabelOf(cv), hasProvider = true)
                                .takeIf { matchesQuery(it.label, it.value) }
                        }
                    val rest = rows.filter { it.value != pinned?.value }

                    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 380.dp)) {
                        if (pinned != null) {
                            item(key = "current-label") {
                                Text("Current", style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.padding(top = 8.dp, bottom = 2.dp))
                            }
                            item(key = "current-row") {
                                ModelRowItem(
                                    label = pinned.label,
                                    secondary = if (pinned.hasProvider) providerLabelOf(activeProvider) else null,
                                    selected = true,
                                ) { onPick("model", pinned.value) }
                            }
                            if (rest.isNotEmpty()) item(key = "current-divider") {
                                HorizontalDivider(Modifier.padding(vertical = 6.dp))
                            }
                        }
                        items(rest, key = { "m:" + it.value }) { row ->
                            ModelRowItem(
                                label = row.label,
                                secondary = if (row.hasProvider) providerLabelOf(activeProvider) else null,
                                selected = false,
                            ) { onPick("model", row.value) }
                        }
                        if (rows.isEmpty() && pinned == null) item(key = "empty") {
                            Text(
                                if (query.isBlank()) "No models on this provider"
                                else "No models match “$query”",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.outline,
                                modifier = Modifier.padding(vertical = 12.dp),
                            )
                        }
                        // The escape hatch: CustomModelDialog collects the id and hands it
                        // back through the SAME onPick every row uses, so no new protocol.
                        item(key = "custom") { ModelRowItem(
                            label = stringResource(R.string.custom_model_menu),
                            secondary = null,
                            selected = false,
                            leading = { Icon(Icons.Filled.Add, contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp)) },
                        ) { showCustomDialog = true } }
                    }
                }

                // Effort, only when the server offers it (model-dependent). A segmented row
                // is a one-tap knob for the 2–5 values it really has; anything longer falls
                // back to the dropdown rather than overflowing the width.
                if (effortOpt != null && !effortOpt.isBoolean() && effortOpt.choices.isNotEmpty()) {
                    Spacer(Modifier.height(16.dp))
                    Text(effortOpt.name, style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (effortOpt.choices.size <= 5) {
                        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                            effortOpt.choices.forEachIndexed { i, c ->
                                SegmentedButton(
                                    selected = c.value == effortOpt.currentValue,
                                    onClick = { onPick(effortOpt.id, c.value) },
                                    shape = SegmentedButtonDefaults.itemShape(index = i, count = effortOpt.choices.size),
                                ) { Text(c.label, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                            }
                        }
                    } else {
                        ConfigDropdown(effortOpt, onPick)
                    }
                }

                // ACP boolean options have no choices to dropdown. Render each as a
                // session switch and send the same string value the core expects.
                if (booleanOptions.isNotEmpty()) {
                    Spacer(Modifier.height(8.dp))
                    booleanOptions.forEach { option ->
                        SettingsSwitchRow(
                            label = option.name,
                            checked = option.booleanValue(),
                            onChange = { on -> onPick(option.id, on.toString()) },
                        )
                    }
                }
            }

            if (showCustomDialog && modelOpt != null) CustomModelDialog(
                initial = modelOpt.currentValue,
                onConfirm = { v ->
                    showCustomDialog = false
                    if (v.isNotBlank()) onPick("model", v)
                },
                onDismiss = { showCustomDialog = false },
            )
        }
    }
}

/** One row in the model list. [hasProvider] is false for live-fetched ids the catalog does
 *  not carry: those get no second line, because the sheet has no provider fact about them
 *  beyond the one list they arrived in and inventing one would be a guess. */
private data class ModelRow(val value: String, val label: String, val hasProvider: Boolean)

@Composable
private fun ModelRowItem(
    label: String,
    secondary: String?,
    selected: Boolean,
    leading: (@Composable () -> Unit)? = null,
    onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick)
            .padding(vertical = 10.dp, horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (leading != null) {
            leading()
            Spacer(Modifier.width(10.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.bodyLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!secondary.isNullOrBlank()) Text(
                secondary, style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        if (selected) Icon(
            Icons.Filled.Check, contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(start = 8.dp).size(20.dp),
        )
    }
}

/** Compact model pill for the input row — the same slot/shape as the MODE pill
 *  beside it. Lists goose's featured models for the current provider plus the
 *  live-known set (same entries as the model sheet lists), and a
 *  "Custom model…" escape hatch for ids the catalog doesn't feature. */
@Composable
internal fun ModelPill(
    opt: ConfigOption?,
    knownModels: Set<String>,
    onPick: (String, String) -> Unit,
    onOpenSheet: () -> Unit,
    // The caller supplies the layout modifier so the pill can be the item that gives
    // way when the composer row runs out of width. Without it the row's LAST child —
    // the send button — is what gets clipped, which is what a chip in this row used to
    // do to it (measured 2026-11-17: the send circle sat half off the screen).
    modifier: Modifier = Modifier,
) {
    fun labelFor(v: String) = if (v == "current") "Provider default"
        else opt?.choices?.firstOrNull { it.value == v }?.label ?: v
    val currentLabel = when {
        opt == null || opt.currentValue.isBlank() -> "Provider default"
        else -> labelFor(opt.currentValue)
    }
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = modifier.clickable(enabled = opt != null) { onOpenSheet() },
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Filled.Psychology, contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurface)
            Spacer(Modifier.width(6.dp))
            Text(currentLabel, style = MaterialTheme.typography.labelLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 130.dp))
        }
    }
}

internal fun fmtTokens(n: Int): String = when {
    n >= 1_000_000 -> "%.1fM".format(n / 1_000_000.0)
    n >= 1_000 -> "${n / 1000}k"
    else -> "$n"
}

/** "2h ago" style timestamp from goose's ISO updatedAt; falls back to the raw value. */
internal fun relativeTime(iso: String): String = runCatching {
    val inst = runCatching { java.time.Instant.parse(iso) }
        .recoverCatching { java.time.OffsetDateTime.parse(iso).toInstant() }
        .recoverCatching { java.time.LocalDateTime.parse(iso).toInstant(java.time.ZoneOffset.UTC) }
        .getOrThrow()
    val secs = java.time.Duration.between(inst, java.time.Instant.now()).seconds
    when {
        secs < 60 -> "just now"
        secs < 3600 -> "${secs / 60}m ago"
        secs < 86400 -> "${secs / 3600}h ago"
        secs < 604800 -> "${secs / 86400}d ago"
        else -> iso.take(10)
    }
}.getOrElse { iso.take(16).replace('T', ' ') }

/** One-time hint on the assistant thread explaining what this privileged conversation is. */
@Composable
internal fun AssistantHint(onDismiss: () -> Unit) {
    Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) {
        Row(Modifier.padding(start = 14.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.always_on_assistant), style = MaterialTheme.typography.titleSmall)
                Text(stringResource(R.string.assistant_actions_note), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IconButton(onClick = onDismiss) { Icon(Icons.Filled.Close, contentDescription = "dismiss") }
        }
    }
}
