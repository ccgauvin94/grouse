// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import id.gauvin.grouse.ui.theme.statusColors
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
import androidx.compose.ui.res.painterResource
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


/** A roam label is BOTH the user's endpoint name and the core's routing key: it is passed to
 *  `roam_connect(card, label)` and becomes the `roam:<label>:<id>` session-id prefix. The core
 *  boundary rejects ':' in that argument, so the check belongs here, before any dial — a label
 *  that gets stored on this screen must not be able to reach the core and fail mid-handshake.
 *  Pure so the rule can be pinned by a JVM test without Compose or Android classes. */
internal const val ROAM_LABEL_MAX_CHARS = 64
private const val ROAM_CARD_SCHEME = "goose+roam://"

internal fun validRoamLabel(label: String): Boolean {
    val value = label.trim()
    return value.isNotEmpty()
        && label == value // the core rejects padded labels too; store/dial the exact string
        && value.length <= ROAM_LABEL_MAX_CHARS
        && ':' !in value
        && value.none { it.isISOControl() }
        && value.any { !it.isWhitespace() }
}

/** The inline error text for an invalid label, or null when it may be stored / dialled.
 *  Kept next to the predicate so a message can never drift from the rule it explains. */
internal fun roamLabelError(label: String): String? = when {
    label.trim().isEmpty() -> "Give the host a name."
    label != label.trim() -> "Remove the spaces at the start or end of the host name."
    ':' in label -> "A host name can't contain ':'. Use a name without colons."
    label.trim().length > ROAM_LABEL_MAX_CHARS ->
        "Keep the host name to $ROAM_LABEL_MAX_CHARS characters or fewer."
    label.any { it.isISOControl() } -> "A host name can't contain line breaks or control characters."
    else -> null
}

/** A bare card starts with `goose+roam://`. Some pairing flows paste/scan a card with a human
 *  label in front of it ("desk: goose+roam://…"); that prefix is a roam label too and must pass
 *  the SAME rule, never be handed to the core as part of the card. */
internal fun roamCardEmbeddedLabel(card: String): String? {
    val at = card.indexOf(ROAM_CARD_SCHEME)
    if (at <= 0) return null
    return card.substring(0, at).trim()
        .trimEnd(':', '=', '-', ',', ';', '\u2013', '\u2014').trim()
        .takeIf { it.isNotEmpty() }
}

/** Strip a scanned/pasted label prefix, leaving only the card the core can decode. */
internal fun roamCardWithoutLabel(card: String): String {
    val at = card.indexOf(ROAM_CARD_SCHEME)
    return if (at > 0) card.substring(at).trim() else card.trim()
}

/** The name actually stored for a card: what the user typed, else a valid label carried by
 *  the card itself. Never a label with ':' — the caller checks [roamCardLabelError] first. */
internal fun roamPeerName(card: String, typedName: String): String =
    typedName.trim().ifBlank { roamCardEmbeddedLabel(card)?.trim().orEmpty() }

/** One gate for BOTH pairing paths (typed name + QR/paste card). A card-supplied label with
 *  ':' is rejected with a clear message rather than silently stripped and dialled. */
internal fun roamCardLabelError(card: String, typedName: String): String? {
    val embedded = roamCardEmbeddedLabel(card)
    if (embedded != null && !validRoamLabel(embedded))
        return "The card's label '$embedded' can't contain ':' — paste the card alone or use a name without colons."
    return roamLabelError(roamPeerName(card, typedName))
}


/** Browse view (DEFAULT): saved endpoints as collapsible groups like projects, each
 *  listing its sessions. Live status shown inline; only ready peers carry sessions. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun RoamBrowse(cm: ConnectionManager, nav: NavController, onOpen: () -> Unit,
    query: String = "", onClearQuery: () -> Unit = {}) {
    var expanded by rememberSaveable { mutableStateOf(listOf<String>()) }
    // An invalid stored label is rejected here, on the Retry tap, with the reason inline;
    // never pass it to connectRoam (and through it core.roamConnect).
    var badLabelPeer by remember { mutableStateOf<Pair<String, String>?>(null) }
    var roamActionsFor by remember { mutableStateOf<SessionInfo?>(null) }
    // Long-press the peer "new chat" + to choose a working dir for that chat.
    var cwdFor by remember { mutableStateOf<String?>(null) }
    // Long-press actions dialog for roam sessions = the same as main chats.
    roamActionsFor?.let { s ->
        SessionActionsDialog(cm, s) { roamActionsFor = null }
    }
    cwdFor?.let { name ->
        RoamNewChatDialog(cm, name) { cwdFor = null }
    }
    // Populate the peer list from the persisted store (cards survive restart).
    LaunchedEffect(Unit) { cm.loadRoamPeers() }
    val status = cm.roamStatus
    val searching = query.isNotBlank()
    // Remote session groups listed per peer; only peers currently CONNECTED (ready) are listed.
    // A peer that isn't connected contributes nothing to a search — its chats are simply not in
    // the directory the filter runs over, which is why the empty state offers "clear" rather
    // than claiming the chat doesn't exist.
    val allByPeer = cm.sessions.value
        .filter { it.sessionId.startsWith("roam:") }
        .mapNotNull { s ->
            val p = ConnectionManager.roamPeer(s.sessionId) ?: return@mapNotNull null
            val caps = cm.capabilitiesForEndpoint("roam:$p")
            if (status[p]?.contentEquals("ready") != true || caps?.sessionList != true) null else p to s
        }
        .groupBy({ it.first }, { it.second })
    // The endpoint NAME is the group for a roam chat, so searching "laptop" surfaces that
    // host's chats the way a project name surfaces filed chats on the Main tab.
    val sessionsByLocalPeer = if (searching)
        allByPeer.mapValues { (peer, ss) -> ss.filter { ConnectionManager.chatMatches(query, it, peer) } }
    else allByPeer
    val peers = if (searching)
        cm.roamPeers.filter { ConnectionManager.peerMatches(query, it.name, allByPeer[it.name].orEmpty()) }
    else cm.roamPeers

    LazyColumn(Modifier.fillMaxWidth().padding(horizontal = 14.dp)) {
        item {
            Text(stringResource(R.string.endpoints), style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(start = 10.dp, top = 10.dp, bottom = 2.dp))
        }
        if (peers.isEmpty()) {
            if (searching) {
                item(key = "roam:nomatch") { DrawerNoMatches(query, onClearQuery) }
            } else {
                item {
                    Text(stringResource(R.string.no_endpoints),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.outline,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp))
                }
            }
        }
        peers.forEach { peer ->
            val peerKey = "peer:${peer.name}"
            val open = peerKey in expanded || searching
            val st = status[peer.name]
            val ready = st == "ready"
            val sessions = sessionsByLocalPeer[peer.name].orEmpty()
            item(key = peerKey) {
                // Each endpoint is a card: colored status dot + name, count of
                // sessions, and a toggle that expands/collapses the chats below.
                // Clicking the NAME (not a caret) drops it down / slides it up.
                // The dot carries the colour; a non-ready phase/error gets a line
                // of its own under the header so a stuck dial is never silent.
                // When expanded, the session rows render INSIDE the card.
                Card(
                    modifier = Modifier.fillMaxWidth()
                        .padding(start = 10.dp, end = 10.dp, bottom = 6.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = CardDefaults.cardColors(
                        containerColor = MaterialTheme.colorScheme.surfaceVariant
                            .copy(alpha = 0.5f))
                ) {
                    Column {
                        Row(Modifier.fillMaxWidth()
                            .combinedClickable(
                                onClick = { expanded = if (open) expanded - peerKey else expanded + peerKey },
                                onLongClick = {
                                    nav.navigate("roam_endpoint/" + Uri.encode(peer.name)) { launchSingleTop = true }
                                })
                            .padding(horizontal = 14.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            // Status dot: online/connecting/error, no text.
                            Box(Modifier.size(10.dp)
                                .background(
                                    when {
                                        ready -> MaterialTheme.statusColors.online
                                        st?.startsWith("connecting") == true -> MaterialTheme.statusColors.connecting
                                        st?.startsWith("error") == true -> MaterialTheme.colorScheme.error
                                        else -> MaterialTheme.colorScheme.outline
                                    },
                                    CircleShape))
                            Spacer(Modifier.width(10.dp))
                            Icon(Icons.Filled.Public, contentDescription = null,
                                modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                            Spacer(Modifier.width(8.dp))
                            Text(peer.name, style = MaterialTheme.typography.bodyLarge,
                                modifier = Modifier.weight(1f),
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (sessions.isNotEmpty()) Text("${sessions.size}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.outline)
                            // New chat ON this peer (session/new on its connection).
                            // Small clickable Add (not IconButton — that forces a 48dp
                            // min touch target, making the collapsed card tall).
                            if (ready) {
                                Box(Modifier.size(24.dp).combinedClickable(
                                    onClick = {
                                        // The core checks the label for roam_new_session too.
                                        val problem = roamLabelError(peer.name)
                                        if (problem != null) {
                                            badLabelPeer = peer.name to "Can't start a chat: $problem"
                                        } else {
                                            cm.newRoamSession(peer.name)
                                            // Leave the browse slide: the chat opens on the
                                            // peer's on_peer_new_session, and this state change
                                            // (currentSession.next) drives the ChatScreen.
                                            onOpen()
                                        }
                                    },
                                    onLongClick = { cwdFor = peer.name }
                                ), contentAlignment = Alignment.Center) {
                                    Icon(Icons.Filled.Add,
                                        contentDescription = "new chat on ${peer.name}",
                                        tint = MaterialTheme.colorScheme.primary)
                                }
                            }
                        }
                        // The dot alone leaves a stuck or failed dial silent. Name the
                        // phase, and for an error show the EXPLANATION (not just the word
                        // "error") with a Retry — the reason must be readable on this
                        // screen, because nothing re-dials behind the user's back now.
                        if (!ready && st != null) {
                            val error = st.startsWith("error")
                            val line = ConnectionManager.roamStatusDetail(st)
                                ?: st.removePrefix("error:").removePrefix("connecting:")
                                    .trim().ifBlank { "connecting" }
                            Row(
                                modifier = Modifier.fillMaxWidth()
                                    .padding(start = 44.dp, end = 8.dp, bottom = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(line,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = when {
                                        error -> MaterialTheme.colorScheme.error
                                        st.startsWith("connecting") -> MaterialTheme.statusColors.connecting
                                        else -> MaterialTheme.colorScheme.outline
                                    },
                                    modifier = Modifier.weight(1f))
                                if (error) TextButton(onClick = {
                                    val problem = roamLabelError(peer.name)
                                    if (problem != null) badLabelPeer = peer.name to problem
                                    else { badLabelPeer = null; cm.connectRoam(peer.name) }
                                }) {
                                    Text("Retry")
                                }
                            }
                        }
                        if (badLabelPeer?.first == peer.name) {
                            Text(badLabelPeer!!.second, color = MaterialTheme.colorScheme.error,
                                style = MaterialTheme.typography.labelSmall,
                                modifier = Modifier.padding(start = 44.dp, end = 8.dp, bottom = 6.dp))
                        }
                        // Sessions live INSIDE the expanded card, with a separator
                        // under the header. Stable per-session keys + deterministic
                        // sort (updatedAt desc, then id) so a session/load bumping
                        // updatedAt can't swallow the tap mid-gesture.
                        if (open && sessions.isNotEmpty()) {
                            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant,
                                modifier = Modifier.padding(horizontal = 14.dp))
                            sessions.sortedWith(
                                compareByDescending<SessionInfo> { it.updatedEpoch() }
                                    .thenBy { it.sessionId }
                            ).forEach { s ->
                                Row(Modifier.fillMaxWidth()
                                    .combinedClickable(
                                        onClick = { cm.openSession(s.sessionId); onOpen() },
                                        onLongClick = { roamActionsFor = s })
                                    .padding(start = 30.dp, end = 12.dp).padding(vertical = 9.dp),
                                    verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f)) {
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            // The same readout the drawer draws: "</>" for a dev
                                            // session, the bubble for a chat. It is shown, not
                                            // toggled — the mode is a tag written at creation and
                                            // goose cannot change one afterwards. Without it a dev
                                            // chat is indistinguishable here.
                                            if (s.isDev) {
                                                Icon(painterResource(R.drawable.ic_dev_mode),
                                                    contentDescription = "dev session",
                                                    modifier = Modifier.size(14.dp),
                                                    tint = MaterialTheme.colorScheme.primary)
                                            } else {
                                                Icon(Icons.AutoMirrored.Filled.Chat,
                                                    contentDescription = "chat session",
                                                    modifier = Modifier.size(14.dp),
                                                    tint = MaterialTheme.colorScheme.outline)
                                            }
                                            Spacer(Modifier.width(4.dp))
                                            Text(s.title.ifBlank { "Untitled chat" },
                                                style = MaterialTheme.typography.bodyLarge,
                                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                        if (s.snippet.isNotBlank())
                                            Text(s.snippet, style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.outline,
                                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                    if (cm.runningElsewhere(s.sessionId)) RunningTurnMarker()
                                    // Green dot: backgrounded content arrived for a
                                    // chat that's not on screen (roam staging).
                                    if (s.hasNew) {
                                        Spacer(Modifier.width(10.dp))
                                        Box(Modifier.size(10.dp).background(MaterialTheme.statusColors.online, CircleShape))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Add/management page (standalone route): this device's identity (incl. a host-scannable
 *  QR), add-host form, and per-host connect/disconnect. Opened from the drawer's
 *  "New connection" item. Full-screen on purpose — the camera card scanner must not sit
 *  under the drawer scrim. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun RoamAddConnectionScreen(cm: ConnectionManager, nav: NavController) {
    var name by remember { mutableStateOf("") }
    var card by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    // Connect on an OLD saved card (or one saved by a build that did not validate) must fail
    // visibly too, not hand a ':' label to core.roamConnect.
    var connectError by remember { mutableStateOf<Pair<String, String>?>(null) }
    // Long-press the header "New chat" to pick a working dir for that chat.
    var roamCwdFor by remember { mutableStateOf<String?>(null) }
    val peers = cm.roamPeers
    val status = cm.roamStatus
    roamCwdFor?.let { peerName -> RoamNewChatDialog(cm, peerName) { roamCwdFor = null } }

    // A scanned card arrives back via the qrscan route's savedStateHandle.
    LaunchedEffect(nav.currentBackStackEntry) {
        nav.currentBackStackEntry?.savedStateHandle
            ?.getStateFlow<String?>("qr_card", null)?.collect { value ->
                if (value != null) {
                    val scanned = value.trim()
                    val embedded = roamCardEmbeddedLabel(scanned)
                    // A QR that carries its own label is only accepted when that label obeys
                    // the same rule as a typed one. Reject it with the reason on screen;
                    // never strip a bad label and silently dial the rest.
                    if (embedded != null && !validRoamLabel(embedded)) {
                        error = roamCardLabelError(scanned, "")
                    } else {
                        error = null
                        card = roamCardWithoutLabel(scanned)
                        if (name.isBlank()) name = embedded?.trim().orEmpty()
                    }
                    nav.currentBackStackEntry?.savedStateHandle?.set("qr_card", null)
                }
            }
    }

    Scaffold(topBar = {
        TopAppBar(
            title = { Text(stringResource(R.string.new_connection)) },
            navigationIcon = {
                IconButton(onClick = { nav.popBackStack() }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "back")
                }
            },
        )
    }) { pad ->
        Column(Modifier.padding(pad).padding(horizontal = 16.dp).fillMaxSize()
            .verticalScroll(rememberScrollState())) {
            SettingsSection("This device") {
                SettingCaption("The host you pair with sees this key. Paste the host's card " +
                    "below, or show this QR / copy this card to a host to pair — then accept " +
                    "this device on the host (`goose roam peers accept`). Either direction works.")
                DeviceQr(cm, modifier = Modifier.size(200.dp).align(Alignment.CenterHorizontally)
                    .padding(vertical = 4.dp))
                SelectionContainer {
                    Text(cm.roamPublicKey, style = MaterialTheme.typography.bodySmall,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace)
                }
                Spacer(Modifier.height(8.dp))
                Row(verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.fillMaxWidth()) {
                    // The shareable card — paste this into `goose roam peers` / a pairing tool.
                    Text(cm.deviceCard, style = MaterialTheme.typography.bodySmall,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                        maxLines = 2, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f))
                    val clip = LocalClipboardManager.current
                    val ctx = LocalContext.current
                    IconButton(onClick = {
                        clip.setText(AnnotatedString(cm.deviceCard))
                        Toast.makeText(ctx, "Card copied", Toast.LENGTH_SHORT).show()
                    }) {
                        Icon(Icons.Filled.ContentCopy, contentDescription = "Copy device card")
                    }
                }
            }
            SettingsSection("Add a host") {
                OutlinedTextField(name, { name = it }, label = { Text(stringResource(R.string.name)) }, singleLine = true,
                    modifier = Modifier.fillMaxWidth())
                OutlinedTextField(card, { card = it }, label = { Text(stringResource(R.string.connection_card)) },
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp), minLines = 2)
                error?.let {
                    Text(it, color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(top = 6.dp))
                }
                Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        nav.navigate("qrscan") { launchSingleTop = true }
                    }) { Text(stringResource(R.string.scan_qr)) }
                    Button(onClick = {
                        // Both halves of the pair are validated BEFORE anything is stored:
                        // the typed label and any label carried by a pasted card. The bare
                        // card is what the core decodes, so a prefix label is stripped here.
                        val candidate = roamPeerName(card, name)
                        val problem = roamCardLabelError(card, candidate)
                        if (problem != null) {
                            error = problem
                        } else {
                            val saveError = cm.addRoamPeer(candidate, roamCardWithoutLabel(card))
                            error = saveError
                            if (saveError == null) { name = ""; card = "" }
                        }
                    }) { Text(stringResource(R.string.save_host)) }
                }
            }
            SettingsSection("Hosts") {
                if (peers.isEmpty())
                    SettingCaption("No hosts yet — paste a connection card from a " +
                        "`goose serve --roam` or `roam share` host.")
                connectError?.let { (who, msg) ->
                    Text("$who: $msg", color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(vertical = 4.dp))
                }
                peers.forEach { peer ->
                    val st = status[peer.name]
                    val ready = st == "ready"
                    val statusColor = when {
                        ready -> MaterialTheme.statusColors.online
                        st?.startsWith("connecting") == true -> MaterialTheme.statusColors.connecting
                        st?.startsWith("error") == true -> MaterialTheme.colorScheme.error
                        else -> MaterialTheme.colorScheme.outline
                    }
                    Row(verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                        Column(Modifier.weight(1f)) {
                            Text(peer.name, style = MaterialTheme.typography.bodyLarge)
                            Text(peer.fingerprint, style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.outline)
                            Text(ConnectionManager.roamStatusShort(st),
                                style = MaterialTheme.typography.labelSmall, color = statusColor)
                            // This column wraps, so the full explanation fits here too.
                            ConnectionManager.roamStatusDetail(st)?.let { detail ->
                                Text(detail, style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.error)
                            }
                        }
                        if (ready) {
                            TextButton(onClick = { cm.disconnectRoam(peer.name) }) { Text(stringResource(R.string.disconnect)) }
                            // New chat ON the peer: session/new on its connection.
                            // Long-press = choose a working dir for the new chat.
                            Box(Modifier.clip(RoundedCornerShape(20.dp)).combinedClickable(
                                onClick = {
                                    val problem = roamLabelError(peer.name)
                                    if (problem != null) {
                                        connectError = peer.name to "Can't start a chat: $problem"
                                    } else {
                                        cm.newRoamSession(peer.name)
                                        // Jump to the chat surface: the session opens on
                                        // the peer's on_peer_new_session once created.
                                        nav.navigate("chat") {
                                            launchSingleTop = true
                                            popUpTo("chat") { inclusive = true }
                                        }
                                    }
                                },
                                onLongClick = { roamCwdFor = peer.name }
                            ).padding(horizontal = 8.dp, vertical = 6.dp)) {
                                Text(stringResource(R.string.new_chat),
                                    style = MaterialTheme.typography.labelLarge,
                                    color = MaterialTheme.colorScheme.primary)
                            }
                        } else {
                            Button(onClick = {
                                val problem = roamLabelError(peer.name)
                                if (problem != null) connectError = peer.name to problem
                                else { connectError = null; cm.connectRoam(peer.name) }
                            }) { Text(stringResource(R.string.connect)) }
                        }
                        IconButton(onClick = { cm.removeRoamPeer(peer.name) }) {
                            Icon(Icons.Filled.Delete, contentDescription = "remove ${peer.name}")
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

/** Endpoint settings page for a specific roam peer (long-press an endpoint card in the
 *  drawer Roam tab). Mirrors ProjectScreen: title = endpoint name, a status section, its
 *  sessions (tap opens, long-press = same actions as main chats), and Disconnect/Remove. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun RoamEndpointScreen(cm: ConnectionManager, nav: NavController, label: String) {
    var actionsFor by remember { mutableStateOf<SessionInfo?>(null) }
    var confirmRemove by remember { mutableStateOf(false) }
    var badLabel by remember { mutableStateOf<String?>(null) }
    var advisorSheet by remember { mutableStateOf(false) }
    actionsFor?.let { s -> SessionActionsDialog(cm, s) { actionsFor = null } }
    if (confirmRemove) AlertDialog(
        onDismissRequest = { confirmRemove = false },
        title = { Text("Remove endpoint?") },
        text = { Text("This removes the saved connection card for '$label'. The host keeps "
            + "running; you can re-add it anytime.") },
        confirmButton = {
            TextButton(onClick = { cm.removeRoamPeer(label); nav.popBackStack() }) {
                Text(stringResource(R.string.delete))
            }
        },
        dismissButton = { TextButton(onClick = { confirmRemove = false }) { Text(stringResource(R.string.cancel)) } },
    )
    val st = cm.roamStatus[label]
    val ready = st == "ready"
    val gooseAvailable = cm.capabilitiesForEndpoint("roam:$label")?.gooseSupport == true
    val historyAvailable = cm.capabilitiesForEndpoint("roam:$label")?.sessionList == true
    val statusColor = when {
        ready -> MaterialTheme.statusColors.online
        st?.startsWith("connecting") == true -> MaterialTheme.statusColors.connecting
        st?.startsWith("error") == true -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.outline
    }
    val sessions = cm.sessions.value
        .filter { ConnectionManager.roamPeer(it.sessionId) == label && historyAvailable }

    // The advisor pin lives on the ENDPOINT's config, so this page reads it rather than
    // trusting a value from the main server. Only a live endpoint can answer.
    LaunchedEffect(label, ready, gooseAvailable) { if (ready && gooseAvailable) cm.readAdvisorFor(label) }
    if (advisorSheet && gooseAvailable) AdvisorModelSheet(cm, peer = label) { advisorSheet = false }

    Scaffold(topBar = {
        TopAppBar(
            title = { Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            navigationIcon = {
                IconButton(onClick = { nav.popBackStack() }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "back")
                }
            }
        )
    }) { pad ->
        LazyColumn(Modifier.padding(pad).padding(horizontal = 12.dp).fillMaxSize()) {
            item {
                SettingsSection("Endpoint") {
                    Row(verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                        Box(Modifier.size(10.dp).background(statusColor, CircleShape))
                        Spacer(Modifier.width(8.dp))
                        Text(ConnectionManager.roamStatusShort(st),
                            style = MaterialTheme.typography.bodyMedium, color = statusColor)
                        Spacer(Modifier.weight(1f))
                        if (ready) {
                            TextButton(onClick = { cm.disconnectRoam(label) }) { Text(stringResource(R.string.disconnect)) }
                        } else {
                            Button(onClick = {
                                val problem = roamLabelError(label)
                                if (problem != null) badLabel = problem
                                else { badLabel = null; cm.connectRoam(label) }
                            }) { Text(stringResource(R.string.connect)) }
                        }
                        IconButton(onClick = { confirmRemove = true }) {
                            Icon(Icons.Filled.Delete, contentDescription = "remove $label")
                        }
                    }
                    badLabel?.let {
                        Text(it, color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(vertical = 4.dp))
                    }
                    // Same row shape as Settings → Dev: one line saying provider · model,
                    // or "Chat's model" when this endpoint holds no pin. Opening it reads
                    // the endpoint's own keys again.
                    if (gooseAvailable) {
                        val (advProvider, advModel) = cm.advisorFor(label)
                        SettingsNavRow(
                            label = "Advisor model",
                            subtitle = advisorModelLabel(advProvider, advModel),
                        ) { advisorSheet = true }
                    }
                }
            }
            item {
                Text(stringResource(R.string.chats), style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(start = 6.dp, top = 12.dp, bottom = 4.dp))
            }
            if (!historyAvailable) {
                item { SettingCaption("Session history is not available on this endpoint.") }
            } else if (sessions.isEmpty()) {
                item { SettingCaption("No chats on this endpoint yet.") }
            } else {
                sessions.sortedWith(
                    compareByDescending<SessionInfo> { it.updatedEpoch() }.thenBy { it.sessionId }
                ).forEach { s ->
                    item(key = "peersess:${s.sessionId}") {
                        Row(Modifier.fillMaxWidth()
                            .combinedClickable(
                                onClick = { cm.openSession(s.sessionId); nav.navigate("chat") { launchSingleTop = true } },
                                onLongClick = { actionsFor = s })
                            .padding(vertical = 9.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    if (s.isDev) {
                                        Icon(painterResource(R.drawable.ic_dev_mode), contentDescription = "dev session",
                                            modifier = Modifier.size(14.dp),
                                            tint = MaterialTheme.colorScheme.primary)
                                    } else {
                                        Icon(Icons.AutoMirrored.Filled.Chat, contentDescription = "chat session",
                                            modifier = Modifier.size(14.dp),
                                            tint = MaterialTheme.colorScheme.outline)
                                    }
                                    Spacer(Modifier.width(4.dp))
                                    Text(s.title.ifBlank { "Untitled chat" },
                                        style = MaterialTheme.typography.bodyLarge,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                if (s.snippet.isNotBlank())
                                    Text(s.snippet, style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.outline,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            if (cm.runningElsewhere(s.sessionId)) RunningTurnMarker()
                            if (s.hasNew) {
                                Spacer(Modifier.width(10.dp))
                                Box(Modifier.size(10.dp).background(MaterialTheme.statusColors.online, CircleShape))
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Prompt for a working dir to create a new chat on a roam peer. goose natively
 *  honors the cwd on session/new (a `serve --roam` host defaults to $HOME
 *  otherwise); blank uses only a cwd known on this peer, never Main's config. */
@Composable
private fun RoamNewChatDialog(cm: ConnectionManager, peerName: String, onDone: () -> Unit) {
    var cwd by rememberSaveable { mutableStateOf("") }
    var labelProblem by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = onDone,
        title = { Text(stringResource(R.string.new_chat_on_peer)) },
        text = {
            Column {
                Text(stringResource(R.string.working_directory_prompt),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline)
                Spacer(Modifier.height(8.dp))
                OutlinedTextField(cwd, { cwd = it }, singleLine = true,
                    placeholder = { Text(stringResource(R.string.cwd_placeholder)) },
                    modifier = Modifier.fillMaxWidth())
                labelProblem?.let {
                    Text(it, color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(top = 6.dp))
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                val problem = roamLabelError(peerName)
                if (problem != null) labelProblem = problem
                else {
                    cm.newRoamSessionIn(peerName, cwd.trim())
                    onDone()
                }
            }) { Text(stringResource(R.string.create)) }
        },
        dismissButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.cancel)) } },
    )
}
