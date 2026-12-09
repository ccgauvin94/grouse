// SPDX-License-Identifier: AGPL-3.0-or-later

@file:OptIn(ExperimentalMaterial3Api::class)

package id.gauvin.grouse

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.compose.ui.graphics.Color
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.core.content.IntentCompat
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MenuBook
import androidx.compose.material.icons.filled.Today
import androidx.compose.material.icons.filled.School
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.ui.res.stringResource
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import id.gauvin.grouse.ui.theme.GooseTheme
import kotlinx.coroutines.launch

/** Entry intents are one-shot: consume a fresh creation's launch intent and every real
 *  `onNewIntent` delivery, but not the replay Android hands a recreated activity. Pure so
 *  the rule (and its rotation case) can be checked without an Activity. */
internal fun shouldConsumeEntryIntent(hasSavedState: Boolean, fromNewIntent: Boolean): Boolean =
    fromNewIntent || !hasSavedState

class MainActivity : FragmentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val cm = ConnectionManager.get(this)
        // A rotation (or any other recreation) replays the SAME intent. New chat / open
        // session / send are one-shot launch instructions: consume them on a fresh start
        // or on a real new delivery, never twice.
        if (shouldConsumeEntryIntent(savedInstanceState != null, false)) handleEntry(intent, cm)
        setContent {
            GooseTheme(dynamicColor = cm.dynamicColor.value) {
                AppRoot(this@MainActivity, cm)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (shouldConsumeEntryIntent(false, true)) {
            handleEntry(intent, ConnectionManager.get(this))
        }
    }

    /** Route share-sheet / shortcut / tile intents into ConnectionManager for the UI to pick up. */
    private fun handleEntry(intent: Intent?, cm: ConnectionManager) {
        when (intent?.action) {
            Intent.ACTION_SEND -> {
                intent.getStringExtra(Intent.EXTRA_TEXT)?.let { cm.pendingShareText.value = it }
                IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.let { readImage(this, it)?.let(cm.pendingShareImages::add) }
            }
            Intent.ACTION_SEND_MULTIPLE ->
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.forEach { readImage(this, it)?.let(cm.pendingShareImages::add) }
            ACTION_NEW_CHAT -> cm.pendingNewChat.value = true
            ACTION_OPEN_SESSION ->
                intent.getStringExtra(EXTRA_SESSION_ID)?.let { cm.pendingOpenSession.value = it }
            // A task push taps HERE, not into a chat: the row, its result line and the
            // rest of the thread are on My Day, and that is the only place they are.
            ACTION_OPEN_MYDAY -> cm.pendingOpenMyDay.value = true
        }
    }

    companion object {
        const val ACTION_NEW_CHAT = "id.gauvin.grouse.NEW_CHAT"
        const val ACTION_OPEN_SESSION = "id.gauvin.grouse.OPEN_SESSION"
        const val EXTRA_SESSION_ID = "id.gauvin.grouse.extra.SESSION_ID"
        const val ACTION_OPEN_MYDAY = "id.gauvin.grouse.OPEN_MYDAY"
    }
}

@Composable
fun AppRoot(activity: FragmentActivity, cm: ConnectionManager) {
    // Lock the app behind biometrics only when the user has opted in (Settings › Security,
    // default off) AND a key is stored AND an authenticator is enrolled.
    val needsLock = remember { cm.store.biometricLock && cm.configured && Biometric.available(activity) }
    // Plain `remember` (NOT rememberSaveable): a saved `unlocked=true` would survive process death
    // and let the app reopen without a prompt. Any recreation must re-lock.
    var unlocked by remember { mutableStateOf(!needsLock) }
    var error by remember { mutableStateOf<String?>(null) }
    // The Compose flag gates the overlay; the manager's flag gates the CORE intents. Report
    // every change (declared before the child tree's effects run) so a lock can never leave a
    // socket dial, a session open or a prompt firing behind the lock screen.
    LaunchedEffect(unlocked) { cm.setUnlocked(unlocked) }
    // True while a prompt is on screen, so a device-credential screen (which stops our activity)
    // doesn't trigger a re-lock / re-prompt loop.
    var authenticating by remember { mutableStateOf(false) }

    fun authenticate() {
        if (authenticating) return
        authenticating = true
        Biometric.prompt(
            activity,
            onSuccess = { authenticating = false; unlocked = true; error = null },
            onFail = { authenticating = false; error = it },
        )
    }

    // Re-lock when backgrounded; (re)prompt when foregrounded while locked. On observer
    // registration the Lifecycle replays up to the current state, so this fires the initial
    // cold-start prompt too.
    val lockOwner = LocalLifecycleOwner.current
    DisposableEffect(lockOwner, needsLock) {
        val obs = LifecycleEventObserver { _, e ->
            if (!needsLock) return@LifecycleEventObserver
            when (e) {
                Lifecycle.Event.ON_STOP -> if (!authenticating) unlocked = false
                Lifecycle.Event.ON_RESUME -> if (!unlocked && !authenticating) authenticate()
                else -> {}
            }
        }
        lockOwner.lifecycle.addObserver(obs)
        onDispose { lockOwner.lifecycle.removeObserver(obs) }
    }

    // The main tree stays composed while locked — the lock screen is an opaque overlay on top.
    // An early return here used to tear the whole UI down on every lock, so unlocking rebuilt
    // the NavHost from scratch: back to the chat route, Settings position and scroll state gone.
    Box(Modifier.fillMaxSize()) {
        MainApp(activity, cm, unlocked)
        if (!unlocked) LockScreen(error) { authenticate() }
    }
}

@Composable
private fun MainApp(activity: FragmentActivity, cm: ConnectionManager, unlocked: Boolean) {    // Ask for notification permission so backgrounded turns can alert (API 33+). Gated on    // unlocked so the dialog doesn't compete with the biometric prompt at cold start.
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val notifPerm = rememberLauncherForActivityResult(
            ActivityResultContracts.RequestPermission()) {}
        LaunchedEffect(unlocked) { if (unlocked) notifPerm.launch(Manifest.permission.POST_NOTIFICATIONS) }
    }

    // Ask for mic up front: push-to-talk needs it, and the assistant VoiceInteractionSession
    // can't request runtime permissions itself — so the app must obtain it through the Activity.
    val micPerm = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // A silent denial left the mic button looking ready and every start
        // failing inside AudioRecord. Say why once, and keep the button tappable.
        if (!granted) cm.voicePermissionDenied()
    }
    LaunchedEffect(unlocked) {
        if (unlocked && ContextCompat.checkSelfPermission(activity, Manifest.permission.RECORD_AUDIO)
            != PackageManager.PERMISSION_GRANTED) {
            micPerm.launch(Manifest.permission.RECORD_AUDIO)
        }
    }

    val nav = rememberNavController()
    // Fresh start connects but opens NOTHING (ConnectionManager.connectHome): no Assistant
    // landing, no resumed chat. A locked first composition is REJECTED at the manager gate
    // without consuming the launch, so the same effect re-issues it on unlock — that is the
    // only deferred action; no session is opened by it.
    LaunchedEffect(unlocked) {
        // …and the launch surface is the landing page. The nav controller restores the last
        // route after a process death, so without this a relaunch dropped the reader straight
        // back into a conversation they never asked to open. Runs BEFORE the intent effects
        // below, so a notification or shortcut still wins. A later re-entry from the lock
        // screen is not a launch (connectHome returns false) and leaves the stack alone.
        if (unlocked && cm.configured && !cm.online.value && cm.connectHome()) {
            nav.navigate("landing") {
                popUpTo(0) { inclusive = true }
                launchSingleTop = true
            }
        }
    }
    // "New chat" from a shortcut/tile: start fresh and land on the chat screen. While locked
    // the one-shot intent stays parked in state; the gate would reject it anyway, and dropping
    // a tap on unlock is worse than re-running this effect when unlocked flips.
    LaunchedEffect(unlocked, cm.pendingNewChat.value) {
        if (unlocked && cm.pendingNewChat.value && cm.configured) {
            cm.pendingNewChat.value = false
            cm.newSession()
            nav.navigate("chat") { popUpTo("chat") { inclusive = true } }
        }
    }
    // A finished-turn notification tap: open that session and land on the chat screen.
    LaunchedEffect(unlocked, cm.pendingOpenMyDay.value) {
        if (unlocked && cm.pendingOpenMyDay.value) {
            if (cm.configured) {
                cm.pendingOpenMyDay.value = false
                // Land on the tab and ask it to re-read: the push is the news, the tab
                // is where the news lives, and a stale list under a fresh notification
                // is the version of this that wastes a tap.
                nav.navigate("myday") { launchSingleTop = true; popUpTo("chat") { inclusive = false } }
                cm.refreshTasks()
            }
        }
    }

    LaunchedEffect(unlocked, cm.pendingOpenSession.value) {
        if (unlocked) cm.pendingOpenSession.value?.let { sid ->
            if (cm.configured) {
                cm.pendingOpenSession.value = null
                // The reader was sent here by the newest message: show that, not the
                // place they last scrolled to.
                cm.openAtNewest.value = sid
                cm.openSession(sid)
                nav.navigate("chat") { popUpTo("chat") { inclusive = true } }
            }
        }
    }

    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val drawerScope = rememberCoroutineScope()
    val backStack by nav.currentBackStackEntryAsState()
    val route = backStack?.destination?.route
    // Tell the core-facing controller where the reader is: a launch's deferred landing on
    // the Assistant thread must not fire once they have gone somewhere else (My Day, a
    // project, a roam endpoint, the drawer). See ConnectionManager.noteRoute.
    LaunchedEffect(route, drawerState.isOpen) { cm.noteRoute(route, drawerState.isOpen) }

    // Approval and form requests are NOT chat-local: a tool can ask while the reader is on
    // My Day, a project or Settings. They are hosted ONCE above the NavHost (below the lock
    // overlay), so no route can park a request with no UI to answer it. A permission belongs
    // to the running turn, so bring that chat forward; recipe parameters may be raised from
    // the catalog, where their own screen is the better context, and only need the sheet.
    // The queues are keyed by the SERVER's request id. Rendering every pending row (each
    // wrapped in `key(id)`) means a second request from another wire cannot evict the first;
    // answering removes only the row with that id. `oldestRequest()` drives the "bring the
    // owning chat forward" effect, and is not a single-slot store.
    val pendingPermissions = cm.permissions
    val pendingElicitations = cm.elicitations
    val oldestPermission = pendingPermissions.oldestRequest()
    val oldestElicitation = pendingElicitations.oldestRequest()
    LaunchedEffect(oldestPermission?.first, route) {
        if (oldestPermission != null && route != "chat" && cm.configured) {
            nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
        }
    }
    LaunchedEffect(oldestElicitation?.first, route) {
        val e = oldestElicitation?.second?.event
        if (e != null && !e.recipeParams && route != "chat" && cm.configured) {
            nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
        }
    }
    fun closeDrawer() = drawerScope.launch { drawerState.close() }
    fun openDrawer() = drawerScope.launch { drawerState.open() }

    ModalNavigationDrawer(
        drawerState = drawerState,
        // No drawer on the onboarding screen, and not once it's mid-swipe-away from "connect"
        // either -- gate strictly on being past onboarding. Also off while the chat's pinned
        // dock is open: a vertical scroll in its nested WebView leaks horizontal drag to this
        // drawer, which would otherwise fling the menu open over the dock.
        gesturesEnabled = cm.configured && route != "connect" && !cm.pinnedDockOpen.value,
        drawerContent = {
            ModalDrawerSheet {
                // Re-fetch the session list whenever the menu opens — it IS the chats list now,
                // so it must reflect renames/archives/new sessions from any client.
                LaunchedEffect(drawerState.isOpen) { if (drawerState.isOpen) cm.refreshSidebar() }
                Column(Modifier.fillMaxHeight().padding(vertical = 12.dp)) {
                    // Main | Roam — the chats world vs. peer management. Roam replaces the old
                    // standalone RoamScreen route entirely. Native Material 3 segmented control.
                    var drawerTab by rememberSaveable { mutableStateOf("main") }
                    // Drawer search text. Saveable, and lives ABOVE the tab bodies so it is not
                    // lost when the other tab's composable leaves composition.
                    var drawerQuery by rememberSaveable { mutableStateOf("") }
                    if (cm.store.roamEnabled) {
                        SingleChoiceSegmentedButtonRow(
                            modifier = Modifier.fillMaxWidth()
                                .padding(horizontal = 12.dp)
                                .padding(bottom = 8.dp)) {
                            SegmentedButton(
                                selected = drawerTab == "main",
                                onClick = { drawerTab = "main" },
                                shape = SegmentedButtonDefaults.itemShape(index = 0, count = 2),
                                modifier = Modifier.weight(1f)
                            ) { Text("Main") }
                            SegmentedButton(
                                selected = drawerTab == "roam",
                                onClick = { drawerTab = "roam" },
                                shape = SegmentedButtonDefaults.itemShape(index = 1, count = 2),
                                modifier = Modifier.weight(1f)
                            ) { Text("Roam") }
                        }
                    } else {
                        if (drawerTab == "roam") drawerTab = "main"
                    }
                    // One filter for both tabs, hoisted here so switching Main/Roam keeps what you
                    // typed. Filtering is client-side over the cached session directory — the
                    // drawer's own data, no round trip — so results are already on screen as you
                    // type, and they survive a dropped connection.
                    DrawerSearchField(
                        query = drawerQuery,
                        onQuery = { drawerQuery = it },
                        placeholder = stringResource(
                            if (drawerTab == "main") R.string.search_chats else R.string.search_endpoints),
                    )
                    if (drawerTab == "main") {
                        if (cm.features.value && cm.assistantEnabled.value) {
                            // My Day replaced the old Assistant button: same privileged thread,
                            // now with the state it maintains under it. Gated by the same switch,
                            // because the state and the assistant are one feature.
                            NavigationDrawerItem(
                                label = { Text("My Day") },
                                icon = { Icon(Icons.Filled.Today, contentDescription = null) },
                                selected = route == "myday",
                                onClick = {
                                    closeDrawer()
                                    nav.navigate("myday") { launchSingleTop = true; popUpTo("chat") { inclusive = false } }
                                },
                                modifier = Modifier.padding(horizontal = 12.dp),
                            )
                            HorizontalDivider(Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
                        }
                        // The whole chats world lives in the menu: projects (collapsible) then free
                        // chats. Tap opens; long-press renames/archives. Scrolls independently so
                        // Settings stays pinned at the bottom.
                        Box(Modifier.weight(1f)) {
                            DrawerChats(cm, onOpen = {
                                // Opening a chat ends the search: leaving the filter live would
                                // make the next drawer open show a mystery subset rather than the
                                // list the user expects to navigate.
                                drawerQuery = ""
                                closeDrawer()
                                nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
                            }, onOpenProject = { p ->
                                closeDrawer()
                                nav.navigate("project/" + Uri.encode(p)) { launchSingleTop = true }
                            }, query = drawerQuery, onClearQuery = { drawerQuery = "" })
                        }
                    } else {
                        Box(Modifier.weight(1f).fillMaxWidth()) {
                            RoamBrowse(cm, nav, onOpen = {
                                drawerQuery = ""
                                closeDrawer()
                                nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
                            }, query = drawerQuery, onClearQuery = { drawerQuery = "" })
                        }
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        // Add/management is a full-screen page (own route) — it carries the
                        // camera QR scanner, which must not sit under the drawer scrim.
                        NavigationDrawerItem(
                            label = { Text("New connection") },
                            icon = { Icon(Icons.Filled.Add, contentDescription = null) },
                            selected = route == "roam_add",
                            onClick = { closeDrawer(); nav.navigate("roam_add") { launchSingleTop = true } },
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    // Shared bottom row, same on both tabs: what the agent can be given, and
                    // when it runs — skills are the notes it pulls in on demand, recipes are
                    // the jobs, the scheduler is their cron, Settings the rest. All server
                    // state previously only reachable by editing files on the box. Compact
                    // rows so the list above keeps the space.
                    HorizontalDivider(Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                        CompactNavItem("Skills", Icons.Filled.School, route == "skills") {
                            closeDrawer(); nav.navigate("skills") { launchSingleTop = true }
                        }
                        CompactNavItem("Recipes", Icons.Filled.MenuBook, route == "recipes") {
                            closeDrawer(); nav.navigate("recipes") { launchSingleTop = true }
                        }
                        CompactNavItem("Settings", Icons.Filled.Settings, route == "settings") {
                            closeDrawer(); nav.navigate("settings") { launchSingleTop = true }
                        }
                    }
                }
            }
        },
    ) {
        Box(Modifier.fillMaxSize()) {
            NavHost(nav, startDestination = if (cm.configured) "landing" else "connect") {
                composable("connect") {
                    ConnectScreen(cm) { nav.navigate("chat") { popUpTo("connect") { inclusive = true } } }
            }
            composable("chat") { ChatScreen(cm, nav, onOpenDrawer = ::openDrawer) }
            composable("myday") { MyDayScreen(cm, nav, onOpenDrawer = ::openDrawer) }
            // An AREA opened from My Day is a case, not a chat: its own surface, where the
            // card, the conversation and the actions taken on them share one timeline
            // (CONTRACT §3.8). The chat route still exists — the timeline's composer sends
            // into it — this is only what a My Day tap lands on.
            composable("thread/{tlabel}") { back ->
                val label = Uri.decode(back.arguments?.getString("tlabel") ?: "")
                ThreadTimelineScreen(cm, nav, label)
            }
            composable("project/{pname}") { back ->
                val pname = Uri.decode(back.arguments?.getString("pname") ?: "")
                ProjectScreen(cm, nav, pname)
            }
            composable("settings") { SettingsScreen(cm, nav, onOpenDrawer = ::openDrawer) }
            composable("roam_add") { RoamAddConnectionScreen(cm, nav) }
            composable("roam_endpoint/{label}") { back ->
                val label = Uri.decode(back.arguments?.getString("label") ?: "")
                RoamEndpointScreen(cm, nav, label)
            }
            composable("qrscan") {
                QrScanScreen(
                    onResult = { card ->
                        // The scanner's previous entry is the standalone add page.
                        nav.previousBackStackEntry?.savedStateHandle?.set("qr_card", card)
                        nav.popBackStack()
                    },
                    onCancel = { nav.popBackStack() },
                )
            }
            composable("extensions") { ExtensionsScreen(cm, nav) }
            composable("instance") { InstanceScreen(cm, nav) }
            composable("goose_config") { GooseConfigScreen(cm, nav) }
            composable("goose_config_detail/{key}/{secret}") { back ->
                val key = Uri.decode(back.arguments?.getString("key") ?: "")
                val secret = back.arguments?.getString("secret") == "1"
                GooseConfigDetailScreen(cm, nav, key, secret)
            }
            composable("recipes") {
                RecipesScreen(cm, nav, onOpenChat = {
                    nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
                })
            }
            composable("skills") { SkillsScreen(cm, nav) }
            composable("skill/{name}") { back ->
                SkillScreen(cm, nav, Uri.decode(back.arguments?.getString("name") ?: ""))
            }
            composable("recipe/{rid}") { back ->
                RecipeScreen(cm, nav, back.arguments?.getString("rid") ?: "", onOpenChat = {
                    nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
                })
            }
            composable("landing") { LandingScreen(cm, onOpenDrawer = ::openDrawer, onNewChat = { mode ->
                cm.newSession(mode = mode)
                nav.navigate("chat") { launchSingleTop = true; popUpTo("landing") { inclusive = true } }
            }, onOpenAssistant = {
                cm.openAssistant()
                nav.navigate("chat") { launchSingleTop = true; popUpTo("landing") { inclusive = true } }
            }, onOpenSession = { sid ->
                cm.openSession(sid)
                nav.navigate("chat") { launchSingleTop = true; popUpTo("landing") { inclusive = true } }
            }) }
            }
            // The one and only host of these sheets. They sit above every route, so a
            // request that lands while the reader is on My Day or Settings is still
            // actionable; ChatScreen deliberately hosts no copies.
            pendingPermissions.forEach { (id, pending) ->
                key(id) {
                    PermissionSheet(pending.event, pending.ownerLabel,
                        onChoose = { cm.answerPermission(id, it) })
                }
            }
            pendingElicitations.forEach { (id, pending) ->
                key(id) {
                    ElicitationSheet(pending.event, pending.ownerLabel,
                        onAccept = { values -> cm.answerElicitation(id, pending.event.recipeParams, values) },
                        onDecline = { cm.answerElicitation(id, pending.event.recipeParams, null) },
                        onCancel = {
                            cm.answerElicitation(id, pending.event.recipeParams, null, cancelled = true)
                        })
                }
            }
        }
    }
}

@Composable
fun LockScreen(error: String?, onUnlock: () -> Unit) {
    // Drawn as an overlay above the still-composed app: must be opaque and swallow every
    // pointer event so nothing shows or scrolls through.
    Box(
        Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) awaitPointerEvent().changes.forEach { it.consume() }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(Icons.Filled.Lock, contentDescription = null, modifier = Modifier.size(48.dp),
                tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.height(10.dp))
            Text("Grouse is locked", style = MaterialTheme.typography.titleMedium)
            if (error != null) {
                Spacer(Modifier.height(4.dp))
                Text(error, style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error)
            }
            Spacer(Modifier.height(14.dp))
            Button(onClick = onUnlock) { Text("Unlock") }
        }
    }
}

/** Compact bottom-nav row for the drawer (Skills/Recipes/Settings) — smaller than
 *  a full NavigationDrawerItem so more drawer height goes to the chats list. */
@Composable
private fun CompactNavItem(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val shape = RoundedCornerShape(8.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .clip(shape)
            .background(
                if (selected) MaterialTheme.colorScheme.secondaryContainer
                else Color.Transparent
            )
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(16.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.width(4.dp))
        Text(label, style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
