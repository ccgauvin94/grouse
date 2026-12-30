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
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.selection.toggleable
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
import androidx.compose.material.icons.filled.Archive
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.Unarchive
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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


/** The new-chat kind as a slide toggle: chat on the LEFT (the default) and dev on the
 *  RIGHT. The two glyphs carry the options (the row no longer says "Dev" next to a stock
 *  Switch) and the thumb slides to whichever is selected. */
@Composable
private fun NewChatKindToggle(devMode: Boolean, onDevModeChange: (Boolean) -> Unit) {
    val thumbOffset by animateDpAsState(
        targetValue = if (devMode) 28.dp else 0.dp,
        animationSpec = tween(durationMillis = 160),
        label = "newChatKindThumb",
    )
    Box(
        modifier = Modifier
            .size(width = 58.dp, height = 30.dp)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.surfaceVariant)
            .border(1.dp, MaterialTheme.colorScheme.outline, CircleShape)
            .toggleable(value = devMode, role = Role.Switch, onValueChange = onDevModeChange)
            .semantics { contentDescription = "Dev chat" }
    ) {
        Box(
            Modifier
                .offset(x = 2.dp + thumbOffset, y = 2.dp)
                .size(26.dp)
                .background(MaterialTheme.colorScheme.primary, CircleShape)
        )
        Row(Modifier.fillMaxSize()) {
            Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                Icon(Icons.AutoMirrored.Filled.Chat, contentDescription = null,
                    tint = if (devMode) MaterialTheme.colorScheme.outline
                           else MaterialTheme.colorScheme.onPrimary,
                    modifier = Modifier.size(16.dp))
            }
            Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.Center) {
                Icon(painterResource(R.drawable.ic_dev_mode), contentDescription = null,
                    tint = if (devMode) MaterialTheme.colorScheme.onPrimary
                           else MaterialTheme.colorScheme.outline,
                    modifier = Modifier.size(16.dp))
            }
        }
    }
}

/** The drawer's chats area: projects (collapsible groups of sessions, grouped by cwd —
 *  grouped by goose's project id) on top,
 *  free chats below. The project list is the union of names seen in session cwds and the
 *  typed-recents store, so a just-created project with no sessions yet still shows.
 *  Tap opens a session; long-press offers Rename / Archive. Lives INSIDE ModalDrawerSheet —
 *  everything here is the app's main menu, not a separate screen. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DrawerChats(cm: ConnectionManager, onOpen: () -> Unit, onOpenProject: (String) -> Unit,
    query: String = "", onClearQuery: () -> Unit = {}) {
    var showNewProject by remember { mutableStateOf(false) }
    // The creation row asks which KIND of chat: a mode is written at `session/new` and
    // cannot be changed afterwards (goose has no tag mutation), so it is chosen here. A
    // slide toggle beside the row rather than a menu, because the default (plain chat)
    // should cost one tap.
    var devMode by remember { mutableStateOf(false) }
    var actionsFor by remember { mutableStateOf<SessionInfo?>(null) }
    // Expansion is the user's own state, kept in the store so the drawer opens the way it
    // was left instead of resetting every launch. rememberSaveable carries it through
    // config changes; the store carries it across process death.
    var expanded by rememberSaveable { mutableStateOf(cm.store.expandedProjects.toList()) }
    // Entire PROJECTS section collapsed/expanded (master toggle), independent of
    // per-project `expanded`.
    var projectsCollapsed by rememberSaveable { mutableStateOf(cm.store.projectsCollapsed) }

    val gooseAvailable = cm.mainCapabilities?.gooseSupport == true
    val historyAvailable = cm.mainCapabilities?.sessionList == true
    actionsFor?.let { s -> SessionActionsDialog(cm, s) { actionsFor = null } }
    if (showNewProject && gooseAvailable) NewProjectDialog(
        cm = cm,
        // Start the first chat FILED under the new project. Not a session in
        // <home>/Projects/<name>: createProject makes a virtual project and no directory,
        // so that path does not exist and session/new refuses it with "invalid directory path".
        // The id is the name the dialog already constrains to the server's slug alphabet.
        onCreated = { name ->
            showNewProject = false
            cm.newChatInProject(name.trim().lowercase())
            onOpen()
        },
        onDismiss = { showNewProject = false },
    )

    // Projects come from the SERVER now (sources/list type=project), and a session belongs to one
    // by project_id. This used to derive both from cwd -- names were the last path segment, which
    // is why they rendered capitalised (the DIRECTORY was capitalised), and the list was padded
    // with locally-remembered names from SharedPreferences, which is why deleted projects lingered
    // as ghosts. Neither source could be renamed, shared between clients, or trusted.
    // The Assistant has its own pinned row at the top of the drawer, so it must not ALSO appear
    // in the grouped lists. It used to fall out naturally: grouping keyed on cwd and the
    // assistant lived at /state, which was not a project. Now it carries a project_id like any
    // other session (the 2026-08-01 migration filed it under "inbox"), so it needs excluding
    // explicitly or it renders twice -- once pinned, once as an ordinary chat.
    val all = cm.sessions.value.filter { ConnectionManager.sessionKind(it) != SessionKind.ASSISTANT }
    // All sessions here are LOCAL — remote (roam peer) sessions moved to the Roam tab's
    // per-peer groups (RoamTabBody). Grouped naively a federated SessionInfo carries the
    // REMOTE server's project_id, so it must never mix into the local project/free split.
    // Filter them out of the drawer explicitly: onCoreSessions keeps roam entries in the
    // shared list for the Roam tab, so without this the Main drawer shows peer chats.
    val localChats = if (historyAvailable) all.filterNot { it.sessionId.startsWith("roam:") } else emptyList()
    val searching = query.isNotBlank()
    // Project names are part of the haystack, not just a label: "grouse" should find the chats
    // filed under the grouse project without knowing their titles. Built once per recomposition
    // from the same list the project cards render from, so the two can't disagree.
    val projectName = cm.projects.value.associate { it.id to it.name }
    // `group` is the project NAME (an id would match nothing but its own digits).
    fun matches(s: SessionInfo) =
        ConnectionManager.chatMatches(query, s, s.projectId?.let { projectName[it] })
    val visibleChats = if (searching) localChats.filter(::matches) else localChats
    val activeChats = visibleChats.filterNot { it.archived }
    val byProjectId = activeChats.groupBy { it.projectId }
    val freeChats = byProjectId[null].orEmpty()
    // One membership rule for the cards below — the same call the project details
    // screen makes, so a card's count and that project's chat list are the same list.
    fun chatsIn(id: String) = ConnectionManager.projectChats(activeChats, id)
    val archivedChats = visibleChats.filter { it.archived }
    // A query hides a project card entirely unless the name itself matches or one of its chats
    // does. Left standing empty, the card reads "this project has no chats" — a false negative
    // that pushes you to conclude the chat was deleted.
    val projects = if (!gooseAvailable) emptyList() else cm.projects.value.filter { proj ->
        !searching ||
            ConnectionManager.queryMatches(query, listOf(proj.name)) ||
            chatsIn(proj.id).isNotEmpty()
    }
    // Fallback membership, partitioned on whether the project EXISTS rather than on the id being
    // null: a session whose project_id names nothing used to render nowhere at all (cards come
    // from `projects`, free chats are keyed on a null id, so it fell between them). It happens
    // when a project is deleted, and when a session list arrives from another wire ahead of the
    // project list -- in both cases the chat must stay reachable instead of silently vanishing.
    val orphanChats = activeChats.filter { it.projectId != null && projects.none { p -> p.id == it.projectId } }
    // Nothing left anywhere: the add-buttons and section headers would be the only rows, which
    // is worse than saying "no matches" and offering the way out. Every list is named rather
    // than leaning on `activeChats` alone, so a newer partition of it cannot quietly stop being
    // counted and turn a real hit into "no matches".
    val nothingFound = searching && activeChats.isEmpty() && freeChats.isEmpty() &&
        orphanChats.isEmpty() && archivedChats.isEmpty() && projects.isEmpty()

    @Composable
    fun sessionRow(s: SessionInfo, indent: Boolean) {
        Row(Modifier.fillMaxWidth()
            .combinedClickable(onClick = { cm.openSession(s.sessionId); onOpen() },
                onLongClick = { if (cm.hasSessionActions(s.sessionId)) actionsFor = s })
            .padding(start = if (indent) 34.dp else 10.dp, end = 8.dp)
            .padding(vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    // "</>" marks a dev session; the bubble marks a normal chat. A readout,
                    // not a toggle: the mode is a tag written at creation and goose cannot
                    // change one afterwards.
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
                    Text((if (s.cached) "Cached · " else "") + s.title.ifBlank { "Untitled chat" }, style = MaterialTheme.typography.bodyLarge,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                // Last-message preview beats "N msgs" as a scent for which chat is which; the
                // count/time line stays as the fallback when the server didn't send one.
                if (s.snippet.isNotBlank())
                    Text(s.snippet, style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.outline,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                else Text(listOf(if (s.messageCount >= 0) "${s.messageCount} msgs" else "", relativeTime(s.updatedAt))
                    .filter { it.isNotBlank() }.joinToString("  ·  "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline, maxLines = 1)
            }
            // A turn still running in a chat that is not on screen.
            if (cm.runningElsewhere(s.sessionId)) RunningTurnMarker()
            // Green dot: backgrounded content arrived for a chat that's not on
            // screen (serve parity with the roam staging indicator).
            if (s.hasNew) {
                Spacer(Modifier.width(10.dp))
                Box(Modifier.size(10.dp).background(MaterialTheme.statusColors.online, CircleShape))
            }
        }
    }

    @Composable
    fun addRow(label: String, indent: Boolean, onClick: () -> Unit) {
        Row(Modifier.fillMaxWidth().clickable(onClick = onClick)
            .padding(start = if (indent) 34.dp else 10.dp)
            .padding(vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Add, contentDescription = null,
                modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.outline)
            Spacer(Modifier.width(8.dp))
            Text(label, style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.outline)
        }
    }

    LazyColumn(Modifier.fillMaxWidth().padding(horizontal = 14.dp)) {
      // Section chrome disappears under a query; only matches and the empty state remain.
      if (gooseAvailable && !nothingFound) {
        item {
          Row(Modifier.fillMaxWidth().clickable {
                  projectsCollapsed = !projectsCollapsed
                  cm.store.projectsCollapsed = projectsCollapsed
              }
              .padding(start = 10.dp, top = 10.dp, bottom = 2.dp),
              verticalAlignment = Alignment.CenterVertically) {
              Text(stringResource(R.string.projects), style = MaterialTheme.typography.labelMedium,
                  color = MaterialTheme.colorScheme.primary)
              Spacer(Modifier.weight(1f))
              // Down = "it will drop open" when collapsed, up = "it will fold away" when open;
              // the description names the TAP, not the current state, so it stays paired with
              // the action rather than with the arrow.
              Icon(if (projectsCollapsed) Icons.Filled.KeyboardArrowDown else Icons.Filled.KeyboardArrowUp,
                  contentDescription = if (projectsCollapsed) "expand projects" else "collapse projects",
                  modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.outline)
          }
        }
      }
        if (gooseAvailable && (!projectsCollapsed || searching)) {
            projects.forEach { proj ->
                val p = proj.name
                val inProject = chatsIn(proj.id)
                // While searching a card is open regardless of the tapped state: a hit you have
                // to tap to reveal isn't a search result, and the collapsed card is exactly as
                // misleading as an empty one.
                val open = proj.id in expanded || searching
                item(key = "project:" + proj.id) {
                    // Project card: Folder icon + name + session count + new-chat button.
                    // Click ANYWHERE toggles the inline session list; LONG-PRESS opens
                    // the project page (options: rename/description/instructions/delete).
                    // No chevron — expansion is driven by tapping the card itself.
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
                                .clip(RoundedCornerShape(14.dp))
                                .combinedClickable(
                                    onClick = {
                                        expanded = if (open) expanded - proj.id else expanded + proj.id
                                        cm.store.expandedProjects = expanded.toSet()
                                    },
                                    onLongClick = { onOpenProject(p) })
                                .padding(start = 14.dp, end = 4.dp).padding(vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically) {
                                Icon(Icons.Filled.Folder, contentDescription = null,
                                    modifier = Modifier.size(20.dp), tint = MaterialTheme.colorScheme.primary)
                                Spacer(Modifier.width(10.dp))
                                Text(p, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f),
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                                if (inProject.isNotEmpty()) Text("${inProject.size}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.outline)
                                // New chat filed under this project, like roam's Add on the card.
                                Box(Modifier.size(24.dp).clickable {
                                    cm.newChatInProject(proj.id); onOpen()
                                }, contentAlignment = Alignment.Center) {
                                    Icon(Icons.Filled.Add,
                                        contentDescription = "new chat in $p",
                                        tint = MaterialTheme.colorScheme.primary)
                                }
                            }
                            // Sessions live INSIDE the expanded card, like the roam
                            // endpoint cards. Divider under the header, then each chat.
                            if (open && inProject.isNotEmpty()) {
                                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant,
                                    modifier = Modifier.padding(horizontal = 10.dp))
                                inProject.forEach { s ->
                                    ProjectSessionRow(s, running = cm.runningElsewhere(s.sessionId),
                                        onOpen = { cm.openSession(s.sessionId); onOpen() },
                                        onLongPress = { if (cm.hasSessionActions(s.sessionId)) actionsFor = s })
                                }
                            }
                        }
                    }
                }
            }
            // Creation rows are not results; they drop out of a filtered list so the only thing
            // on screen is what matched.
            if (gooseAvailable && !searching) item { addRow("New project", indent = false) { showNewProject = true } }
        }
        if (!nothingFound) {
            item {
                Text(stringResource(R.string.chats), style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(start = 10.dp, top = 16.dp, bottom = 2.dp))
            }
        }
        if (!searching) item {
            // One row rather than a two-item menu: a plain chat is the common case, so the tap
            // makes it and the kind is a toggle you set first. A menu charged two taps for the
            // default and buried the dev option where nobody looked twice.
            Row(Modifier.fillMaxWidth().clickable {
                    // A dev chat's mode is written at session/new and cannot be changed after,
                    // so it is read here, then cleared: the next plain chat must not inherit it.
                    cm.newSession(mode = if (devMode && gooseAvailable) "dev" else null)
                    devMode = false
                    onOpen()
                }
                .padding(start = 10.dp, end = 4.dp)
                .padding(vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically) {
                // Same mark the session row uses, so the choice is visible before it is made.
                if (devMode) {
                    Icon(painterResource(R.drawable.ic_dev_mode), contentDescription = null,
                        modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                } else {
                    Icon(Icons.Filled.Add, contentDescription = null,
                        modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.outline)
                }
                Spacer(Modifier.width(8.dp))
                Text(if (devMode) "New dev chat" else "New chat",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.outline, modifier = Modifier.weight(1f))
                // Its own target: flipping the toggle must not also create the chat the row makes.
                if (gooseAvailable) NewChatKindToggle(devMode, onDevModeChange = { devMode = it })
            }
        }
        // Remote (roam peer) sessions no longer render here — the Roam tab owns them.
        items(freeChats, key = { "s:" + it.sessionId }) { s -> sessionRow(s, indent = false) }
        // Unfiled-in-practice chats sit with the other chats rather than in a group of their own:
        // they are ordinary loose chats from the user's side, the project they name is just gone.
        items(orphanChats, key = { "o:" + it.sessionId }) { s -> sessionRow(s, indent = false) }
        if (nothingFound) {
            item(key = "nomatch") { DrawerNoMatches(query, onClearQuery) }
        }
        // Archived chats stay reachable (restorable via long-press -> Unarchive).
        if (archivedChats.isNotEmpty()) {
            item {
                Text(stringResource(R.string.archived), style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.outline,
                    modifier = Modifier.padding(start = 10.dp, top = 16.dp, bottom = 2.dp))
            }
            items(archivedChats, key = { "a:" + it.sessionId }) { s -> sessionRow(s, indent = false) }
        }
    }
}

/** Indented session row used inside an expanded project card (a plain Column, so it
 *  cannot reuse the LazyColumn-scoped `sessionRow`). Tap opens the chat; long-press
 *  opens the session actions dialog. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectSessionRow(s: SessionInfo, running: Boolean, onOpen: () -> Unit, onLongPress: () -> Unit) {
    Row(Modifier.fillMaxWidth()
        .combinedClickable(onClick = onOpen, onLongClick = onLongPress)
        .padding(start = 30.dp, end = 12.dp).padding(vertical = 9.dp),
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
                Text((if (s.cached) "Cached · " else "") + s.title.ifBlank { "Untitled chat" }, style = MaterialTheme.typography.bodyLarge,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (s.snippet.isNotBlank())
                Text(s.snippet, style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            else Text(listOf(if (s.messageCount >= 0) "${s.messageCount} msgs" else "", relativeTime(s.updatedAt))
                .filter { it.isNotBlank() }.joinToString("  ·  "),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline, maxLines = 1)
        }
        if (running) RunningTurnMarker()
        if (s.hasNew) {
            Spacer(Modifier.width(10.dp))
            Box(Modifier.size(10.dp).background(MaterialTheme.statusColors.online, CircleShape))
        }
    }
}

/** The drawer's search field. Sits under the Main/Roam tab row, above the chat list. Owns no
 *  state — the query is hoisted to the drawer host so switching tabs keeps what you typed and
 *  there is ONE filter rather than two that disagree.
 *
 *  BasicTextField, not TextField/SearchBar: Material's own container and outline would draw a
 *  second surface inside this one, and SearchBar wants a full-screen search route that a narrow,
 *  scrimmed, swipe-to-close drawer sheet cannot host. Same reasoning as the chat composer's. */
@Composable
fun DrawerSearchField(query: String, onQuery: (String) -> Unit, placeholder: String) {
    Surface(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(Modifier.padding(start = 12.dp, end = 6.dp).padding(vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Search, contentDescription = null,
                modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.outline)
            Spacer(Modifier.width(10.dp))
            Box(Modifier.weight(1f)) {
                if (query.isEmpty()) {
                    Text(placeholder, style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.outline,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                BasicTextField(
                    value = query,
                    onValueChange = onQuery,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(
                        color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            // The X appears only once there's something to clear: an always-present affordance
            // inside a swipe-to-close drawer invites a mis-tap that shuts the menu.
            if (query.isNotEmpty()) {
                Box(Modifier.size(28.dp).clickable { onQuery("") },
                    contentAlignment = Alignment.Center) {
                    Icon(Icons.Filled.Close, contentDescription = "clear search",
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.outline)
                }
            }
        }
    }
}

/** The drawer's empty-result row, shared by both tabs so "nothing matched" reads the same
 *  whether you filtered local chats or endpoints. It NAMES ITS OWN SCOPE: a search that covers
 *  only titles has to say so, or a miss reads as "that chat is gone". */
@Composable
fun DrawerNoMatches(query: String, onClear: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Text(stringResource(R.string.no_matching_chats, query),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
            textAlign = TextAlign.Center)
        Spacer(Modifier.height(4.dp))
        Text(stringResource(R.string.no_matching_chats_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.outline,
            textAlign = TextAlign.Center)
        TextButton(onClick = onClear) { Text(stringResource(R.string.clear_search)) }
    }
}

/** Actions for one session: Rename / Move to project / Archive / Delete, and (from the chat's
 *  app-bar menu) the background-task list at the head.
 *  Archive hides (history stays server-side, restorable via unarchive); Delete is goose's real
 *  session/delete (≥1.44 -- the old "-32601 no delete" note is obsolete) and is permanent.
 *  Move is the sanctioned working_dir rewrite -- also the repair for chats stranded by a
 *  renamed project directory.
 *
 *  [onActivity] adds the "Background tasks" row and is what the chat's "…" menu passes; a
 *  long-press in the drawer leaves it null, because there is no chat on screen to report on.
 *  [sessionActions] = false is the Assistant thread: notify and the scheduler find it by id
 *  and by the exact title "Assistant", so renaming, archiving or deleting it from a menu would
 *  break the scheduled runs. */
@Composable
internal fun SessionActionsDialog(
    cm: ConnectionManager,
    s: SessionInfo,
    // onDone stays LAST so the drawer's call sites keep their trailing lambda.
    onActivity: (() -> Unit)? = null,
    sessionActions: Boolean = true,
    onDone: () -> Unit,
) {
    var mode by remember(s.sessionId) { mutableStateOf("menu") }
    when (mode) {
        "menu" -> SessionActionsSheet(cm, s, onDone, onActivity, sessionActions) { mode = it }
        "rename" -> {
            var newName by remember(s.sessionId) { mutableStateOf(s.title) }
            AlertDialog(
                onDismissRequest = onDone,
                title = { Text(stringResource(R.string.rename_chat)) },
                text = { OutlinedTextField(newName, { newName = it }, singleLine = true,
                    modifier = Modifier.fillMaxWidth()) },
                confirmButton = {
                    TextButton(enabled = newName.isNotBlank(), onClick = {
                        cm.renameSession(s.sessionId, newName); onDone()
                    }) { Text(stringResource(R.string.rename)) }
                },
                dismissButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.cancel)) } },
            )
        }
        "move" -> {
            AlertDialog(
                onDismissRequest = onDone,
                title = { Text(stringResource(R.string.move_to_project)) },
                text = {
                    // The project list comes from the server and has no upper bound. In a plain
                    // Column it grew past the dialog and clipped Cancel, trapping the reader in
                    // the chooser. A bounded, weighted LazyColumn scrolls the choices while the
                    // real dialog button below stays reachable.
                    Column(Modifier.fillMaxWidth().heightIn(max = 320.dp)) {
                        LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                            item {
                                // Sets project_id. It used to rewrite working_dir, which also moved
                                // where the session's tools ran -- filing a chat and re-homing it
                                // were one act.
                                TextButton(enabled = s.projectId != null, onClick = {
                                    cm.fileSession(s.sessionId, null); onDone()
                                }) { Text(stringResource(R.string.chats_no_project)) }
                                HorizontalDivider()
                            }
                            items(cm.projects.value, key = { it.id }) { proj ->
                                TextButton(enabled = proj.id != s.projectId, onClick = {
                                    cm.fileSession(s.sessionId, proj.id); onDone()
                                }) { Text(proj.name) }
                            }
                        }
                    }
                },
                confirmButton = {},
                dismissButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.cancel)) } },
            )
        }
        "artifacts" -> {
            val items = remember(s.sessionId) { cm.artifacts(s.sessionId) }
            AlertDialog(
                onDismissRequest = onDone,
                title = { Text("Artifacts") },
                text = {
                    if (items.isEmpty()) Text("No files or images in this chat yet.")
                    else Column(Modifier.fillMaxWidth().heightIn(max = 320.dp)) {
                        LazyColumn(Modifier.fillMaxWidth()) {
                            items(items, key = { it.itemId + it.name + it.seq }) { art ->
                                Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                                    Text(art.name, style = MaterialTheme.typography.bodyMedium)
                                    Text("${art.kind} · ${art.mime} · ${art.bytes} bytes",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.outline)
                                    if (art.kind == "file" && art.path.isNotBlank()) {
                                        TextButton(enabled = cm.gooseSupported(s.sessionId), onClick = {
                                            cm.fetchFile(AttachedFile(art.name, art.mime, art.bytes.toLong(),
                                                art.path, art.sha256), s.sessionId)
                                        }) { Text("Fetch") }
                                    }
                                }
                            }
                        }
                    }
                },
                confirmButton = { TextButton(onClick = onDone) { Text("Close") } },
            )
        }
        "archive" -> AlertDialog(
            onDismissRequest = onDone,
            title = { Text(stringResource(R.string.archive_chat_question)) },
            text = { Text("“${s.title.ifBlank { "Untitled chat" }}” leaves this list; the history " +
                "stays on the server.") },
            confirmButton = { TextButton(onClick = {
                cm.archiveSession(s.sessionId); onDone()
            }) { Text(stringResource(R.string.archive)) } },
            dismissButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.cancel)) } },
        )
        "delete" -> AlertDialog(
            onDismissRequest = onDone,
            title = { Text(stringResource(R.string.delete_chat_question)) },
            text = { Text("Permanently deletes “${s.title.ifBlank { "Untitled chat" }}” and its " +
                "history from the server. Archive instead if you might want it back.") },
            confirmButton = { TextButton(onClick = {
                cm.deleteSession(s.sessionId); onDone()
            }) { Text(stringResource(R.string.delete), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton(onClick = onDone) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
/** The long-press menu itself: a bottom sheet of one-tap rows.
 *
 *  It used to be an AlertDialog whose body was a Column of TextButtons: a title, then six
 *  48dp platform buttons inside the dialog's own 24dp margins, with "Rename…", "Archive…",
 *  "Delete…" ellipses promising a second dialog that the row already opens. A sheet is the
 *  phone's own idiom for a context menu, sits under the thumb, and gives every action an icon
 *  so the destructive one reads as destructive before it is pressed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SessionActionsSheet(
    cm: ConnectionManager,
    s: SessionInfo,
    onDone: () -> Unit,
    onActivity: (() -> Unit)?,
    sessionActions: Boolean,
    onPick: (String) -> Unit,
) {
    val peer = ConnectionManager.roamPeer(s.sessionId)
    val caps = cm.capabilitiesForSession(s.sessionId)
    val goose = caps?.gooseSupport == true
    val canDelete = caps?.sessionDelete == true
    ModalBottomSheet(onDismissRequest = onDone) {
        Column(Modifier.padding(bottom = 12.dp)) {
            Column(Modifier.padding(start = 20.dp, end = 20.dp)) {
                Text(
                    s.title.ifBlank { "Untitled chat" },
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (peer != null) Text(
                    "Lives on $peer",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
            Spacer(Modifier.height(6.dp))
            // Background tasks first, above a rule: it is a readout of this chat, not an edit
            // of it, and the mark is the one the header shows while work is live.
            if (onActivity != null && goose) {
                SheetRow(label = stringResource(R.string.background_tasks), onClick = onActivity) {
                    // Same mark as the header, with the same live count — the 18dp slot is
                    // unchanged so the row's gutter and the glyph's optical size stay put.
                    val running = cm.activity.value.count { it.running }
                    Box(Modifier.size(18.dp)) {
                        BackgroundTasksGlyph(
                            Modifier.fillMaxSize(),
                            tint = MaterialTheme.colorScheme.onSurface,
                        )
                        if (running > 0) {
                            BackgroundTasksCount(
                                count = running,
                                size = 14.dp,
                                modifier = Modifier.align(Alignment.TopEnd)
                                    .offset(x = 3.dp, y = (-3).dp),
                            )
                        }
                    }
                }
                if (sessionActions) HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 6.dp))
            }
            if (sessionActions && (goose || canDelete)) {
                // Projects and export are LOCAL concepts — the fork's federation routes
                // rename/archive/delete to the owning peer (since roam-4), but a remote session
                // can't be filed into this server's projects or exported here.
                if (goose) {
                    SheetAction(Icons.Filled.Edit, stringResource(R.string.rename_chat_menu)) { onPick("rename") }
                    if (peer == null) {
                        SheetAction(Icons.Filled.Folder, stringResource(R.string.move_to_project_menu)) { onPick("move") }
                        SheetAction(Icons.Filled.Share, stringResource(R.string.export_chat)) {
                            cm.exportSession(s.sessionId)
                            onDone()
                        }
                    }
                    if (s.archived) SheetAction(Icons.Filled.Unarchive, stringResource(R.string.unarchive_chat)) {
                        cm.unarchiveSession(s.sessionId)
                        onDone()
                    }
                    SheetAction(Icons.Filled.Folder, "Artifacts") { onPick("artifacts") }
                    SheetAction(Icons.Filled.Archive, stringResource(R.string.archive_chat_menu)) { onPick("archive") }
                    HorizontalDivider(Modifier.padding(horizontal = 20.dp, vertical = 6.dp))
                }
                if (canDelete) SheetAction(Icons.Filled.Delete, stringResource(R.string.delete_chat_menu), danger = true) {
                    onPick("delete")
                }
            }
        }
    }
}

/** One row of the sheet: icon, label, the whole row as the target. 12dp vertical padding is
 *  a comfortable target without the platform button's built-in margins. */
@Composable
private fun SheetAction(
    icon: ImageVector,
    label: String,
    danger: Boolean = false,
    onClick: () -> Unit,
) {
    SheetRow(label = label, danger = danger, onClick = onClick) {
        Icon(
            icon,
            contentDescription = null,
            tint = if (danger) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.size(18.dp),
        )
    }
}

/** A sheet row whose leading mark the caller supplies, so a drawn glyph (the background-tasks
 *  diamond) and a Material icon land at the same optical size and the same 14dp gutter. */
@Composable
private fun SheetRow(
    label: String,
    danger: Boolean = false,
    onClick: () -> Unit,
    leading: @Composable () -> Unit,
) {
    val tint = if (danger) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    Row(
        Modifier.fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        leading()
        Spacer(Modifier.width(14.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge, color = tint)
    }
}


/** Create a project on the server, then open its first chat. No ACP directory-listing or mkdir
 *  method exists, so ConnectionManager.createProject runs a throwaway fast-model session that
 *  executes the mkdir (see its doc) — the busy state here covers that round trip. */
@Composable
private fun NewProjectDialog(cm: ConnectionManager, onCreated: (String) -> Unit, onDismiss: () -> Unit) {
    var name by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text(stringResource(R.string.new_project)) },
        text = {
            Column {
                Text(stringResource(R.string.new_project_guidelines),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline)
                Spacer(Modifier.height(8.dp))
                OutlinedTextField(name, { name = it }, singleLine = true, enabled = !busy,
                    placeholder = { Text(stringResource(R.string.example_project)) }, modifier = Modifier.fillMaxWidth())
                if (busy) {
                    Spacer(Modifier.height(10.dp))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(10.dp))
                        Text(stringResource(R.string.creating_on_server), style = MaterialTheme.typography.bodySmall)
                    }
                }
                error?.let {
                    Spacer(Modifier.height(8.dp))
                    Text(it, style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = name.isNotBlank() && !busy, onClick = {
                busy = true; error = null
                cm.createProject(name) { err ->
                    if (err == null) onCreated(name) else { busy = false; error = err }
                }
            }) { Text(stringResource(R.string.create)) }
        },
        dismissButton = { TextButton(onClick = onDismiss, enabled = !busy) { Text(stringResource(R.string.cancel)) } },
    )
}
