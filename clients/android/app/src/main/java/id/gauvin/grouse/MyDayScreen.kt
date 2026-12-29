// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.navigation.NavController
import id.gauvin.grouse.ui.theme.statusColors
import java.time.Instant
import java.time.ZoneId

/**
 * My Day — the Assistant tab, with the always-on thread at the top and the assistant's
 * own working state under it.
 *
 * The lists are assistant-state's `item` rows (open loops, waiting-ons, obligations)
 * fetched over a deterministic `tools/call`, so opening this tab costs milliseconds and
 * no model turn (CONTRACT §3.3). The server has no push for them — briefings change the
 * state in their own sessions — so freshness is pull-shaped by design: on open, on the
 * refresh affordance, and after every action the core re-reads and re-emits.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MyDayScreen(cm: ConnectionManager, nav: NavController, onOpenDrawer: () -> Unit) {
    var draft by rememberSaveable { mutableStateOf("") }
    // The item being closed, and which way: `done` (it happened) or `dropped` (it does
    // not matter). The note is REQUIRED by the workflow even though the tool accepts an
    // empty one: a closed item with no line is what makes the next briefing re-raise it.
    // Which thread groups the user CLOSED. Open is the default and the state records the
    // exceptions: a board that arrives folded behind a chevron is not inline, and a header
    // showing "N items" is a number you cannot act on. A Set is not Bundle-friendly, so the
    // state is a separator-joined string; it is only ever read whole, and rememberSaveable
    // keeps a rotation from folding what you just opened.
    var collapsedLabels by rememberSaveable { mutableStateOf("") }
    var closing by remember { mutableStateOf<TaskItem?>(null) }
    // The + box: one line of text, filed by the assistant in the issue chat it opens.
    var adding by remember { mutableStateOf(false) }
    var addText by rememberSaveable { mutableStateOf("") }
    var closeState by remember { mutableStateOf("done") }

    // Paint what this device last showed, then refresh: the cached board is a disk read
    // and one callback, so the tab has rows immediately instead of a spinner, and it is
    // the only thing that fills it when there is no wire (offline, cold start).
    LaunchedEffect(cm.mainCapabilities?.gooseSupport) {
        if (cm.mainCapabilities?.gooseSupport != true) return@LaunchedEffect
        cm.paintTasks()
        if (cm.online.value) cm.refreshTasks()
    }

    if (cm.online.value && cm.mainCapabilities?.gooseSupport != true) {
        Text("My Day requires a Goose-compatible endpoint")
        return
    }

    // Every way into the conversation lands here. `openAssistant()` only SELECTS the thread in
    // the core — My Day is a separate route, so without this the tap looked dead while the chat
    // behind it had already switched, which is exactly how the card's "Open" behaved.
    val toChat: () -> Unit = {
        nav.navigate("chat") { launchSingleTop = true; popUpTo("chat") { inclusive = true } }
    }

    if (adding) {
        AlertDialog(
            onDismissRequest = { adding = false },
            title = { Text("New") },
            text = {
                OutlinedTextField(
                    value = addText,
                    onValueChange = { addText = it },
                    placeholder = { Text("What do you need?") },
                    minLines = 2,
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = addText.isNotBlank(),
                    onClick = {
                        cm.newIssue(addText)
                        addText = ""
                        adding = false
                        toChat()
                    },
                ) { Text("Add") }
            },
            dismissButton = { TextButton(onClick = { adding = false }) { Text("Cancel") } },
        )
    }

    Scaffold(topBar = {
        TopAppBar(
            title = { Text("Assistant") },
            navigationIcon = {
                IconButton(onClick = onOpenDrawer) { Icon(Icons.Filled.Menu, contentDescription = "menu") }
            },
            actions = {
                if (cm.mainCapabilities?.gooseSupport == true) {
                    IconButton(onClick = { adding = true }) {
                        Icon(Icons.Filled.Add, contentDescription = "new")
                    }
                    if (cm.tasksLoading.value) {
                        CircularProgressIndicator(Modifier.size(20.dp).padding(end = 4.dp), strokeWidth = 2.dp)
                    } else {
                        IconButton(onClick = { cm.refreshTasks() }) {
                            Icon(Icons.Filled.Refresh, contentDescription = "refresh")
                        }
                    }
                }
            }
        )
    }) { pad ->
        LazyColumn(
            Modifier.padding(pad).fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            // The always-on thread first: this tab replaces the drawer's Assistant button,
            // so the way into the conversation has to be the first thing on it.
            item {
                AssistantCard(
                    cm,
                    draft,
                    onChange = { draft = it },
                    onOpen = { cm.openAssistant(); toChat() },
                    onSend = { text -> cm.askAssistant(text); draft = ""; toChat() },
                )
            }

            item { SensitivityStrip(cm) }

            cm.tasksError.value?.let { msg ->
                item {
                    Card(shape = RoundedCornerShape(12.dp)) {
                        Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                msg,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.error,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                enabled = cm.mainCapabilities?.gooseSupport == true,
                                onClick = { if (cm.mainCapabilities?.gooseSupport == true) cm.refreshTasks() }
                            ) { Text("Retry") }
                        }
                    }
                }
            }

            // Handed-over work and open loops together, GROUPED BY THREAD.
            //
            // A label is not a container — one area carries its obligations and the work
            // handed over for it over months — so the list groups by it and lets a group
            // with more than one entry open up. A single-entry label gets NO header:
            // nesting one row under a chevron costs a tap to reveal the identical thing,
            // and at the last count the in-play set was 21 entries over 19 labels, so a
            // header per label would be all headers and no rows.
            val handed = cm.handedTasks.value
            val all = cm.openTasks.value
            // Snoozed rows arrive in the SAME section as awake ones (server-side a snoozed
            // item is still open, it is only quiet), so a partition here is what makes the
            // Snooze button observable at all. Read the clock once per composition: a row
            // whose snooze has just expired reads as open, which is exactly what the
            // server does on its next rank.
            val nowMs = System.currentTimeMillis()
            val snoozed = all.filter { it.isSnoozedAt(nowMs) }
            val open = all.filterNot { it.isSnoozedAt(nowMs) }
            val inPlay: List<DayEntry> = handed.map { DayEntry.Run(it) } + open.map { DayEntry.Loop(it) }
            // Newest first, because the list is a TIMELINE of what the assistant added.
            // The server orders by salience, which answers a different question ("what
            // matters most"); the row's own stamp answers "what happened when", and with
            // the date printed on every row the sequence has to be the sort order or the
            // page reads as dates scattered at random. `groupBy` keeps first appearance,
            // so a thread group still lands at the position of its freshest row.
            val timeline = inPlay.sortedByDescending { it.stampMs }
            val groups = timeline.groupBy { it.thread }.toList()
            val collapsed = collapsedLabels.split(LABEL_SEP).filter { it.isNotBlank() }.toSet()

            item { SectionHeader("Open", inPlay.size) }
            if (inPlay.isEmpty() && cm.tasksError.value == null) {
                item { EmptyRow(if (cm.online.value) "Nothing open. The assistant adds here when a briefing finds something." else "Not connected — the lists load once the server is reachable.") }
            }
            groups.forEach { (label, entries) ->
                val collapsible = label.isNotBlank() && entries.size > 1
                if (collapsible) {
                    item(key = "thread:$label") {
                        ThreadRow(
                            label = label,
                            count = entries.size,
                            open = label !in collapsed,
                            onToggle = { collapsedLabels = toggleLabel(collapsedLabels, label) },
                            onDiscuss = {
                                // A thread gets its own conversation: same label, own
                                // session, every globally-enabled tool, and a seeded
                                // opening line naming what it holds. The panel above that
                                // chat paints this thread's rows inline, so the composer
                                // is left EMPTY — the context is already on screen, and a
                                // pre-filled prompt is a message you did not write.
                                cm.openThreadChat(label)
                                cm.pendingDraft.value = ""
                                // The TIMELINE, not the chat: an area is a case file, and the
                                // conversation is one of the things in it.
                                nav.navigate("thread/" + Uri.encode(label)) {
                                    launchSingleTop = true
                                    popUpTo("chat") { inclusive = false }
                                }
                            },
                        )
                    }
                }
                if (!collapsible || label !in collapsed) {
                    // A row behind a header is painted narrower than a row that stands on
                    // its own, so the group reads as a group instead of as siblings of its
                    // own chevron. Only the START edge moves: the cards keep their right
                    // edge, which is what makes the nesting legible rather than just small.
                    val nested = if (collapsible) Modifier.padding(start = GROUP_INDENT) else Modifier
                    entries.forEach { entry ->
                        when (entry) {
                            is DayEntry.Run -> item(key = "task:${entry.task.id}") {
                                HandedRow(
                                    entry.task,
                                    modifier = nested,
                                    onOpen = {
                                        // The session that did the work has the history —
                                        // go there; fall back to the thread chat when the
                                        // worker is gone.
                                        if (entry.task.sessionId.isNotBlank()) {
                                            cm.openSession(entry.task.sessionId)
                                        } else if (entry.task.thread.isNotBlank()) {
                                            cm.openThreadChat(entry.task.thread)
                                        }
                                        toChat()
                                    },
                                )
                            }
                            is DayEntry.Loop -> item(key = entry.task.id) {
                                val t = entry.task
                                TaskRow(
                                    t,
                                    modifier = nested,
                                    onDone = { closing = t; closeState = "done" },
                                    onAnswer = { option -> cm.answerDecision(t.id, option) },
                                    onPrepared = { p, verdict ->
                                    if (verdict == "send") cm.sendPrepared(t.id, p)
                                    else cm.decidePrepared(t.id, p.hash, verdict)
                                },
                                    onDrop = { closing = t; closeState = "dropped" },
                                    onSnooze = {
                                        // Snooze to tomorrow morning, not "+24h": the point is
                                        // to be quiet overnight and be back before the 06:00
                                        // digest, and "+24h" from an evening tap would skip
                                        // that briefing entirely.
                                        cm.snoozeTask(t.id, nextMorning().toString(), "snoozed from My Day")
                                    },
                                    onOpen = { cm.discussItem(t); toChat() },
                                )
                            }
                        }
                    }
                }
            }

            if (snoozed.isNotEmpty()) {
                item { SectionHeader("Snoozed", snoozed.size) }
                items(snoozed, key = { "sn-${it.id}" }) { t ->
                    TaskRow(
                        t,
                        snoozed = true,
                        onDone = { closing = t; closeState = "done" },
                        onDrop = { closing = t; closeState = "dropped" },
                        onSnooze = {
                            // "Wake" is a snooze into the past: the server's own wake pass
                            // (rank/maintain) flips it back to open, and until that runs the
                            // row already reads as open here because its until has passed.
                            cm.snoozeTask(t.id, Instant.now().toString(), "brought back from My Day")
                        },
                        onOpen = { cm.discussItem(t); toChat() },
                    )
                }
            }

            // "Recently done" has to MEAN it: the server's own order is by salience,
            // which for a closed row says nothing about when it closed.
            val done = cm.doneTasks.value.sortedByDescending { it.doneStampMs() }
            item { SectionHeader("Recently done", done.size) }
            items(done, key = { "done-${it.id}" }) { t -> DoneRow(t) }
            item { Spacer(Modifier.height(24.dp)) }
        }
    }

    closing?.let { t ->
        CloseItemDialog(
            title = t.title,
            state = closeState,
            onClose = { resolution -> cm.closeTask(t.id, closeState, resolution); closing = null },
            onCancel = { closing = null },
        )
    }
}

/** The assistant thread's entry point: who it is, how fresh its last briefing is, and a
 *  one-line composer so a thought does not need a navigation to be written down. */
@Composable
private fun AssistantCard(
    cm: ConnectionManager,
    draft: String,
    onChange: (String) -> Unit,
    onOpen: () -> Unit,
    onSend: (String) -> Unit,
) {
    val thread = cm.sessions.value.firstOrNull { it.sessionId == cm.assistantSessionId() }
    // Briefing health, same rule as the chat header: green while the hourly job is keeping
    // up, amber when it is late, red when it has stopped. Overnight the gap is expected.
    //
    // The push stamp (`lastBriefingAt`) only exists once a briefing push has ARRIVED — on a
    // device that has never had one it reads 0, which painted a red dot and "briefed never"
    // over a perfectly healthy assistant. The thread's own `updatedAt` is the honest
    // fallback (briefings append to it, and nothing else moves it while you are idle), so
    // take whichever is newer and say NOTHING when neither is known.
    val threadStamp = thread?.updatedEpoch() ?: 0L
    val lastBriefing = maxOf(cm.store.lastBriefingAt, threadStamp)
    val ageMin = if (lastBriefing > 0) (System.currentTimeMillis() - lastBriefing) / 60000 else Long.MAX_VALUE
    val activeHrs = java.time.ZonedDateTime.now().hour in 7..22
    val dot = when {
        lastBriefing <= 0 -> null
        ageMin <= (if (activeHrs) 90 else 12 * 60) -> MaterialTheme.statusColors.online
        ageMin <= (if (activeHrs) 180 else 15 * 60) -> MaterialTheme.statusColors.connecting
        else -> MaterialTheme.colorScheme.error
    }
    val lastSeen = if (lastBriefing > 0) relativeTime(Instant.ofEpochMilli(lastBriefing).toString()) else ""
    // The thread's own last line, when the session list knows it: the drawer already
    // carries session/list's snippet, so the card needs no extra round trip.
    val snippet = thread?.snippet.orEmpty()

    Card(shape = RoundedCornerShape(16.dp)) {
        Column(Modifier.fillMaxWidth().padding(14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box {
                    Icon(Icons.Filled.Psychology, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                    // No stamp, no dot: an unknown age is not the same as a stale one.
                    dot?.let {
                        Surface(
                            color = it,
                            shape = RoundedCornerShape(50),
                            modifier = Modifier.size(8.dp).align(Alignment.TopEnd),
                        ) {}
                    }
                }
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Text("Assistant", style = MaterialTheme.typography.titleSmall)
                    Text(
                        if (lastSeen.isBlank()) "always on" else "always on · briefed $lastSeen",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.outline,
                    )
                }
                TextButton(onClick = onOpen) { Text("Open") }
            }
            if (snippet.isNotBlank()) {
                Spacer(Modifier.height(6.dp))
                Text(
                    snippet,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = onChange,
                    placeholder = { Text("Message the assistant") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                    keyboardActions = KeyboardActions(onSend = { if (draft.isNotBlank()) onSend(draft) }),
                )
                Spacer(Modifier.width(6.dp))
                IconButton(onClick = { if (draft.isNotBlank()) onSend(draft) }, enabled = draft.isNotBlank()) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "send")
                }
            }
        }
    }
}

/** One row of the in-play list, before grouping: either something the assistant is
 *  doing (a `task`) or something it is reporting (an item). Both carry a thread label,
 *  which is the only thing that decides how they group. */
private sealed interface DayEntry {
    val thread: String

    /** When it entered the board, as the ISO instant the server stamped it with. */
    val stamp: String

    /** Sort key. A row without a parseable stamp sorts last rather than first: an
     *  unknown date is old news, and it must not push today's items down the list. */
    val stampMs: Long get() = stampMillis(stamp)

    data class Run(val task: AgentTask) : DayEntry {
        override val thread: String get() = task.thread
        override val stamp: String get() = task.createdAt
    }

    data class Loop(val task: TaskItem) : DayEntry {
        override val thread: String get() = task.thread
        override val stamp: String get() = task.firstSeen
    }
}

/** Epoch millis for a server stamp, or `Long.MIN_VALUE` when there is none or it will
 *  not parse — so a missing date sorts to the bottom instead of masquerading as 1970. */
internal fun stampMillis(iso: String): Long {
    if (iso.isBlank()) return Long.MIN_VALUE
    return runCatching { Instant.parse(iso) }
        .recoverCatching { java.time.OffsetDateTime.parse(iso).toInstant() }
        .recoverCatching { java.time.LocalDateTime.parse(iso).atZone(ZoneId.systemDefault()).toInstant() }
        .getOrNull()?.toEpochMilli() ?: Long.MIN_VALUE
}

/** When a closed row left the board — its `closed_at`, or when it was added if the
 *  server predates that column. */
internal fun TaskItem.doneStampMs(): Long =
    stampMillis(closedAt.ifBlank { firstSeen })

/** "added 17:36" / "added yesterday" / "added Mon" / "added Oct 24".
 *
 *  A timeline needs a date a person can read at a glance, and one format does not fit
 *  every age: the clock time is what you want for something that arrived today, the
 *  weekday for this week, and the date for anything older. The clock and the zone are
 *  ARGUMENTS so the branches are testable — a label function that reads `Instant.now()`
 *  internally can only be tested against the day it was written. */
/** "Waiting on them since 10:32" for a row the user has already acted on; blank otherwise.
 *  Same three ages as [stampLabel]: the clock today, the weekday this week, then the date. */
internal fun waitingLabel(
    iso: String,
    now: Instant = Instant.now(),
    zone: ZoneId = ZoneId.systemDefault(),
): String = stampLabel(iso, prefix = "Waiting on them since", now = now, zone = zone)

internal fun stampLabel(
    iso: String,
    prefix: String = "added",
    now: Instant = Instant.now(),
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    if (iso.isBlank()) return ""
    val at = stampMillis(iso)
    if (at == Long.MIN_VALUE) return ""
    val local = Instant.ofEpochMilli(at).atZone(zone)
    val today = now.atZone(zone).toLocalDate()
    val day = local.toLocalDate()
    val days = java.time.temporal.ChronoUnit.DAYS.between(day, today)
    val locale = java.util.Locale.getDefault()
    val text = when {
        // 0 is today; a negative difference is a clock-skewed "future" stamp, which is
        // still something that just arrived.
        days <= 0L -> "%02d:%02d".format(local.hour, local.minute)
        days == 1L -> "yesterday"
        days < 7L -> day.dayOfWeek.getDisplayName(java.time.format.TextStyle.SHORT, locale)
        day.year == today.year ->
            day.month.getDisplayName(java.time.format.TextStyle.SHORT, locale) + " " + day.dayOfMonth
        else -> day.month.getDisplayName(java.time.format.TextStyle.SHORT, locale) +
            " " + day.dayOfMonth + ", " + day.year
    }
    return "$prefix $text"
}

/** Separator for the expanded-labels string. A unit separator cannot appear in a
 *  normalised label (those are `[a-z0-9-]`), so parsing can never split one in two. */
private const val LABEL_SEP = "\u0001"

/** How far a row inside an open thread sits in from the header above it. One step of the
 *  spacing scale past the card gap: enough to read as nested, not so much that a three-line
 *  card loses a quarter of its width on a phone. */
private val GROUP_INDENT = 20.dp

internal fun toggleLabel(csv: String, label: String): String {
    val set = csv.split(LABEL_SEP).filter { it.isNotBlank() }.toSet()
    val next = if (label in set) set - label else set + label
    return next.joinToString(LABEL_SEP)
}

/** A thread with more than one entry: its name, how many are under it, and the way
 *  into its own conversation. */
@Composable
private fun ThreadRow(
    label: String,
    count: Int,
    open: Boolean,
    onToggle: () -> Unit,
    onDiscuss: () -> Unit,
) {
    Card(
        shape = RoundedCornerShape(12.dp),
        onClick = onToggle,
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f)),
    ) {
        Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(
                if (open) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                contentDescription = if (open) "collapse" else "expand",
                tint = MaterialTheme.colorScheme.outline,
                modifier = Modifier.size(18.dp),
            )
            Spacer(Modifier.width(6.dp))
            Text(
                threadName(label),
                style = MaterialTheme.typography.titleSmall,
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text("$count", style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.outline)
            TextButton(onClick = onDiscuss, contentPadding = PaddingValues(horizontal = 8.dp)) {
                Text("Discuss")
            }
        }
    }
}

@Composable
private fun SectionHeader(title: String, count: Int) {
    Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, style = MaterialTheme.typography.titleSmall)
        if (count > 0) {
            Spacer(Modifier.width(8.dp))
            Text("$count", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.outline)
        }
    }
}

@Composable
private fun EmptyRow(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.outline,
        modifier = Modifier.padding(vertical = 8.dp),
    )
}

/** One open item. The body taps through to the assistant thread; the three actions are the
 *  whole vocabulary the server acts on (close / snooze / it was never real). A snoozed row
 *  is the same card with its wake time in the meta line and Snooze swapped for Wake —
 *  otherwise the two states are indistinguishable, which is the bug this section exists for. */
/** One open loop, as a card.
 *
 *  Shared with the thread chat's panel (`ChatScreen`), which is why it is `internal` and
 *  why `actions` exists: in My Day the three buttons ARE the vocabulary, but a card shown
 *  above a conversation is context, and acting on it belongs where the list of everything
 *  lives. A card that offers buttons in one place and not the other is still one card. */
@Composable
internal fun TaskRow(
    t: TaskItem,
    modifier: Modifier = Modifier,
    snoozed: Boolean = false,
    actions: Boolean = true,
    onDone: () -> Unit = {},
    onDrop: () -> Unit = {},
    onSnooze: () -> Unit = {},
    onOpen: () -> Unit = {},
    onAnswer: (String) -> Unit = {},
    onPrepared: (Prepared, String) -> Unit = { _, _ -> },
) {
    val meta = listOfNotNull(
        wakeLabel(t.snoozeUntil).takeIf { snoozed && it.isNotBlank() },
        // The timeline anchor, first on the line so the stamps line up down the list.
        stampLabel(t.firstSeen).takeIf { it.isNotBlank() },
        threadName(t.thread).takeIf { it.isNotBlank() },
        dueLabel(t.dueAt).takeIf { it.isNotBlank() },
        t.kind.takeIf { it.isNotBlank() && it != "commitment" },
    ).joinToString(" · ")
    Card(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        onClick = onOpen,
        // Asleep reads as asleep: a snoozed row sits in its own section AND is muted, so the
        // tap that put it there is visible without reading the button label back.
        colors = if (snoozed) {
            CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f))
        } else {
            CardDefaults.cardColors()
        },
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp)) {
            Text(t.title, style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis)
            if (t.detail.isNotBlank()) {
                Spacer(Modifier.height(2.dp))
                Text(
                    t.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // Its own line, in colour: the row is open but the next move is not the user's,
            // and that has to be readable without opening it.
            val waiting = waitingLabel(t.waitingSince)
            if (waiting.isNotBlank()) {
                Spacer(Modifier.height(4.dp))
                Text(waiting, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.tertiary)
            }
            if (meta.isNotBlank()) {
                Spacer(Modifier.height(4.dp))
                Text(meta, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline)
            }
            t.prepared?.let { p ->
                Spacer(Modifier.height(8.dp))
                PreparedBlock(p, actions = actions, onVerdict = { verdict -> onPrepared(p, verdict) })
            }
            if (actions) {
                val decision = t.decision
                if (decision != null && decision.state == "open") {
                    // A decision is answered by its options, not by "Done": the choice
                    // IS the action. Labels are the server's, shown verbatim.
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        decision.options.forEach { option ->
                            TextButton(
                                onClick = { onAnswer(option.id) },
                                contentPadding = PaddingValues(horizontal = 8.dp),
                            ) { Text(option.label) }
                        }
                    }
                } else {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        TextButton(onClick = onDone, contentPadding = PaddingValues(horizontal = 8.dp)) { Text("Done") }
                        TextButton(onClick = onSnooze, contentPadding = PaddingValues(horizontal = 8.dp)) {
                            Text(if (snoozed) "Wake" else "Snooze")
                        }
                        TextButton(onClick = onDrop, contentPadding = PaddingValues(horizontal = 8.dp)) { Text("Not real") }
                    }
                }
            }
        }
    }
}

/** Prepared work on a row: the reply, steps or options the assistant wrote so the user
 *  does not start from a blank page.
 *
 *  Four lines until tapped, because a card list is scanned and a draft is read. Copy
 *  puts the text on the clipboard and records it as used; nothing here sends it.
 *  Dismiss takes it away for good. With `actions` off (the card above a thread chat)
 *  the text is shown and the buttons are not, as for the row's own actions. */
@Composable
private fun PreparedBlock(p: Prepared, actions: Boolean, onVerdict: (String) -> Unit) {
    var expanded by rememberSaveable(p.hash) { mutableStateOf(false) }
    // Send confirms once, naming who it goes to: a sent mail cannot be taken back.
    var confirming by remember { mutableStateOf(false) }
    if (confirming) {
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Send this reply?") },
            text = {
                Column {
                    Text("To: ${p.sendTo}", style = MaterialTheme.typography.bodySmall)
                    if (p.sendCc.isNotBlank()) Text("Cc: ${p.sendCc}", style = MaterialTheme.typography.bodySmall)
                    Text(p.sendSubject, style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
                    Spacer(Modifier.height(6.dp))
                    Text(p.body, style = MaterialTheme.typography.bodySmall, maxLines = 12, overflow = TextOverflow.Ellipsis)
                }
            },
            confirmButton = {
                TextButton(onClick = { confirming = false; onVerdict("send") }) { Text("Send") }
            },
            dismissButton = { TextButton(onClick = { confirming = false }) { Text("Cancel") } },
        )
    }
    val clip = LocalClipboardManager.current
    val ctx = LocalContext.current
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = if (p.stale) 0.25f else 0.55f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp)) {
            Text(
                preparedLabel(p),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.primary,
            )
            if (p.title.isNotBlank()) {
                Text(p.title, style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
            }
            if (p.oddRequest) {
                Text(
                    "The mail asked for something other than an answer. Read it before you use this.",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Spacer(Modifier.height(4.dp))
            Text(
                p.body,
                style = MaterialTheme.typography.bodySmall,
                maxLines = if (expanded) Int.MAX_VALUE else 4,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth().clickable { expanded = !expanded },
            )
            if (actions) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    if (p.canSend) {
                        TextButton(
                            onClick = { confirming = true },
                            contentPadding = PaddingValues(horizontal = 8.dp),
                        ) { Text("Send") }
                    }
                    TextButton(
                        onClick = {
                            clip.setText(AnnotatedString(p.body))
                            Toast.makeText(ctx, "Copied", Toast.LENGTH_SHORT).show()
                            onVerdict("used")
                        },
                        contentPadding = PaddingValues(horizontal = 8.dp),
                    ) { Text("Copy") }
                    if (p.state == "ready") {
                        TextButton(
                            onClick = { onVerdict("dismissed") },
                            contentPadding = PaddingValues(horizontal = 8.dp),
                        ) { Text("Dismiss") }
                    }
                }
            }
        }
    }
}

/** One handed-over task. Read-only on purpose: the state moves from the server
 *  (a turn updating it), and the action a person takes is to go and look at what
 *  came back — so the whole card taps through to the session that did the work
 *  rather than offering buttons that would need an intent the core does not have. */
@Composable
internal fun HandedRow(t: AgentTask, modifier: Modifier = Modifier, onOpen: () -> Unit = {}) {
    val reviewing = t.state == "review"
    val meta = listOfNotNull(
        if (reviewing) "ready for review" else "working",
        stampLabel(t.createdAt, "started").takeIf { it.isNotBlank() },
        t.thread.takeIf { it.isNotBlank() }?.let(::threadName),
        artifactsLabel(t.artifacts),
    ).joinToString(" · ")
    Card(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        onClick = onOpen,
        colors = if (reviewing) {
            CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer)
        } else {
            CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f))
        },
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp)) {
            Text(t.title, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            // The line it came back with is the point of the row once it is done;
            // while it runs, what was asked for is the only honest thing to show.
            val body = if (t.result.isNotBlank()) t.result else t.request
            if (body.isNotBlank()) {
                Spacer(Modifier.height(2.dp))
                Text(
                    body,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.height(4.dp))
            Text(meta, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline)
        }
    }
}

/** "2 files · deck.pdf" — a count plus the first name, because a task's value is
 *  usually a file and the full path list belongs in the thread, not in a meta line. */
private fun artifactsLabel(paths: List<String>): String {
    if (paths.isEmpty()) return ""
    val first = paths.first().substringAfterLast('/')
    return if (paths.size == 1) first else "${paths.size} files · $first"
}

/** Whether this row is asleep right now. A snooze whose `until` has passed IS open — the
 *  server wakes it on its next rank pass, and until then it is still quiet only if `until`
 *  is in the future. An unparseable stamp reads as snoozed: keep it quiet rather than
 *  shout about something the user asked not to be shown. */
internal fun TaskItem.isSnoozedAt(nowMs: Long): Boolean {
    if (state != "snoozed") return false
    val until = runCatching { Instant.parse(snoozeUntil) }.getOrNull() ?: return true
    return until.toEpochMilli() > nowMs
}

/** The thread label as a reader wants it. The server's labels are normalised slugs
 *  (`chami-billing`), so hyphens become spaces and the first letter is capitalised — there is
 *  nothing to look up, because a label is all a thread is. An item with no label shows none
 *  rather than an empty segment in the meta line. */
internal fun threadName(label: String): String {
    val words = label.trim().replace('-', ' ').replace('_', ' ').trim()
    if (words.isEmpty()) return ""
    return words.replaceFirstChar { it.titlecase() }
}

/** When a snoozed row comes back: "wakes in 6h" / "wakes tomorrow 05:00". Short on purpose —
 *  it shares a line with the thread and the due date. */
private fun wakeLabel(iso: String): String {
    if (iso.isBlank()) return ""
    val until = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    val zone = java.time.ZoneId.systemDefault()
    val mins = java.time.Duration.between(Instant.now(), until).toMinutes()
    if (mins <= 0) return "wakes now"
    val local = until.atZone(zone)
    return when {
        mins < 90 -> "wakes in ${mins}m"
        mins < 12 * 60 -> "wakes in ${mins / 60}h"
        java.time.LocalDate.now(zone) == local.toLocalDate() -> "wakes ${local.hour}:%02d".format(local.minute)
        else -> "wakes tomorrow ${local.hour}:%02d".format(local.minute)
    }
}

/** The next 05:00 local, which is the point of a snooze from this tab: quiet overnight and
 *  back before the 06:00 morning digest. A flat "+24h" from an evening tap would land AFTER
 *  that digest and silently skip a whole day of the assistant's attention. */
internal fun nextMorning(): Instant {
    val zone = java.time.ZoneId.systemDefault()
    val now = java.time.ZonedDateTime.now(zone)
    var wake = now.toLocalDate().atTime(5, 0).atZone(zone)
    if (wake.isBefore(now.plusHours(1))) wake = wake.plusDays(1)
    return wake.toInstant()
}

/** `due_at` arrives as a bare date ("2026-07-05") or a naive datetime ("2026-10-15T15:30").
 *  `relativeTime` parses neither, so it printed the raw string; what a reader needs is
 *  whether it is overdue and by how much. Past days dominate this list, hence "overdue". */
internal fun dueLabel(iso: String): String {
    if (iso.isBlank()) return ""
    val date = runCatching {
        runCatching { java.time.LocalDate.parse(iso.take(10)) }
            .recoverCatching { java.time.OffsetDateTime.parse(iso).toLocalDate() }
            .recoverCatching { java.time.LocalDateTime.parse(iso).toLocalDate() }
            .getOrThrow()
    }.getOrNull() ?: return "due ${iso.take(10)}"
    // `DAYS.between(a, b)` is b - a, so NOW must come first for a future due date to be
    // positive. With the arguments the other way round every branch inverted: an item due in
    // a week read "overdue 7d" and the flu shot, 15 days past, read "due in 15d".
    val days = java.time.temporal.ChronoUnit.DAYS.between(java.time.LocalDate.now(), date)
    return when {
        days <= -14 -> "overdue ${-days / 7}w"
        days < 0 -> "overdue ${-days}d"
        days == 0L -> "due today"
        days == 1L -> "due tomorrow"
        days <= 30 -> "due in ${days}d"
        else -> "due ${date.month.getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.getDefault())} ${date.dayOfMonth}"
    }
}

/** A closed item: struck through, with the resolution line that closed it. Read-only — the
 *  history is the answer to "did I actually deal with that", so it is not there to be edited. */
@Composable
private fun DoneRow(t: TaskItem) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(
                Icons.Filled.Check,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.outline,
                modifier = Modifier.size(14.dp),
            )
            Spacer(Modifier.width(6.dp))
            Text(
                t.title,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline,
                textDecoration = TextDecoration.LineThrough,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        val closed = stampLabel(t.closedAt.ifBlank { t.firstSeen }, "closed")
        if (t.resolution.isNotBlank() || closed.isNotBlank()) {
            Text(
                listOf(t.resolution, closed).filter { it.isNotBlank() }.joinToString(" · "),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.outline,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 20.dp),
            )
        }
    }
}

/**
 * How eagerly the assistant surfaces things — the one knob, drawn as what it does.
 *
 * Five levels, because that is what the server stores (`state_sensitivity`), and tapping
 * one moves the cooldowns, the "still hot" bar and the per-run budget together. The line
 * underneath is the honest part: how many rows are only COOLING DOWN (the class this knob
 * moves), how many it would recommend right now, the observed rate per day, and how often
 * the model spoke past the recommendation — which is the number that says which way to
 * drag. Numbers come from the server's `sensitivity_preview`, so the strip cannot drift
 * from the policy it is a picture of.
 */
@Composable
private fun SensitivityStrip(cm: ConnectionManager) {
    val raw = cm.sensitivity.value
    LaunchedEffect(raw) { if (raw == null) cm.refreshSensitivity() }
    val data = remember(raw) {
        raw?.let { runCatching { org.json.JSONObject(it) }.getOrNull() }
    } ?: return
    val current = data.optString("current", "normal")
    val order = listOf("calm", "quieter", "normal", "keener", "eager")
    val levels = data.optJSONObject("levels")
    val here = levels?.optJSONObject(current)
    val cooling = here?.optInt("cooling_down", 0) ?: 0
    val now = here?.optInt("would_recommend_now", 0) ?: 0
    val perDay = data.optDouble("per_day_surfaced", 0.0)
    val overridden = data.optInt("overridden", 0)

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "How much it surfaces",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    current,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Spacer(Modifier.height(6.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                order.forEachIndexed { i, level ->
                    val selected = level == current
                    // The bar grows with the level, so the control reads as a dial rather
                    // than as five buttons: height IS the meaning.
                    val h = (6 + i * 4).dp
                    Box(
                        Modifier
                            .weight(1f)
                            .height(h)
                            .clip(RoundedCornerShape(3.dp))
                            .background(
                                if (selected) MaterialTheme.colorScheme.primary
                                else MaterialTheme.colorScheme.outlineVariant
                            )
                            .clickable { cm.refreshSensitivity(level) }
                    )
                }
            }
            Spacer(Modifier.height(6.dp))
            Text(
                buildString {
                    append("$cooling cooling")
                    append(" · $now now")
                    if (perDay > 0) append(" · ${"%.1f".format(perDay)}/day")
                    if (overridden > 0) append(" · $overridden overrides 7d")
                },
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.outline,
            )
        }
    }
}
