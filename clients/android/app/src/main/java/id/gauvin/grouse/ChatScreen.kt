// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import id.gauvin.grouse.ui.theme.GrouseShapes
import id.gauvin.grouse.ui.theme.statusColors
import android.content.Context
import android.content.Intent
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
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.FactCheck
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.InsertDriveFile
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.*
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.height
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.mapSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.toMutableStateMap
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.NavController
import com.halilibo.richtext.markdown.Markdown
import com.halilibo.richtext.ui.material3.RichText
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.contentOrNull
import uniffi.grouse_core.ActiveWork


/** What fills the window, GROUPED the way goose defines it (`context/report`).
 *
 *  `category` is the class (`tool_definitions`, `additional_instructions`, …) and `label` is
 *  the thing (a tool, a hint file, an extension). A flat list of segments therefore prints
 *  the class forty times — which is exactly what this used to do — while the informative
 *  string sits in a field nobody shows. So: one row per category with its total, and its
 *  segments nested under it, collapsed until tapped.
 *
 *  This is a different measurement from the donut: goose tokenizes the request it WOULD send
 *  next, the donut shows the provider's billed count for the request it already sent. They
 *  are ~7k apart on a 165k conversation, which is why the caption calls it an estimate.
 *
 *  [loading] covers the seconds it takes on a long chat — the server tokenizes every message,
 *  and the previous answer stays on screen underneath while it does. */
@Composable
fun ContextBreakdown(
    report: ContextReport,
    modifier: Modifier = Modifier,
    loading: Boolean = false,
    /** The provider-billed token count (the donut's `used`) for this chat, when known —
     *  used to reconcile goose's estimate with what the provider actually counts (gh#143). */
    billed: Int? = null,
    onRefresh: (() -> Unit)? = null,
) {
    val total = report.total.coerceAtLeast(1)
    val groups = report.groups()
    // A withheld-schema group is bigger than the request it belongs to, so the
    // bar scales to the widest row rather than pinning that one full width.
    val scale = groups.maxOfOrNull { it.tokens }?.coerceAtLeast(total) ?: total
    // Which categories are open. Empty = the compact view, which is the point: a 600k-token
    // chat has ~40 segments and none of them belong on screen at once.
    val open = remember(report) { mutableStateOf(emptySet<String>()) }
    Column(modifier.padding(start = 18.dp, end = 18.dp, top = 4.dp).fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.context_breakdown), style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
            if (loading) {
                Text(stringResource(R.string.context_measuring),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline,
                    modifier = Modifier.padding(end = 6.dp))
            }
            Text(fmtTokens(report.total.toInt()) + (if (report.limit > 0) " / ${fmtTokens(report.limit.toInt())}" else ""),
                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline,
                modifier = if (onRefresh != null) {
                    Modifier.clickable { onRefresh() }
                } else Modifier)
        }
        if (report.autoCompactionPending) {
            Text(stringResource(R.string.context_compaction_pending),
                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(top = 2.dp))
        }
        groups.forEach { group ->
            val isOpen = open.value.contains(group.category)
            val label = contextCategoryLabel(group.category)
            Column(Modifier.fillMaxWidth().clickable {
                open.value = if (isOpen) open.value - group.category else open.value + group.category
            }) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 4.dp)) {
                    if (group.children.size > 1) {
                        Text(if (isOpen) "▾" else "▸", style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.outline,
                            modifier = Modifier.padding(end = 4.dp))
                    } else {
                        Spacer(Modifier.width(10.dp))
                    }
                    Text(label, style = MaterialTheme.typography.labelSmall,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Text(fmtTokens(group.tokens.toInt()), style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.outline)
                }
                Box(Modifier.fillMaxWidth().padding(start = 14.dp, top = 2.dp).height(3.dp)
                    .clip(RoundedCornerShape(2.dp)).background(MaterialTheme.colorScheme.surfaceVariant)) {
                    Box(Modifier.fillMaxWidth((group.tokens.toFloat() / scale).coerceIn(0f, 1f))
                        .fillMaxHeight().background(MaterialTheme.colorScheme.primary.copy(alpha = 0.75f)))
                }
                if (isOpen) {
                    group.children.forEach { seg ->
                        Row(verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(start = 24.dp, top = 3.dp).fillMaxWidth()) {
                            Text(seg.label.ifBlank { seg.category },
                                style = MaterialTheme.typography.labelSmall,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f))
                            Text(fmtTokens(seg.tokens.toInt()), style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.outline)
                        }
                    }
                }
            }
        }
        // Reconcile with the provider-billed number the donut shows. goose's estimate counts
        // visible text, tool requests and tool results with its own tokenizer; a provider
        // that replays the assistant's thinking with every request (`preserves_thinking` —
        // our opencode-go models) reports far more. Measured: the gap on five long chats
        // tracked the replayed thinking text's size (~3.3 chars/token) almost exactly —
        // ~200k on a 24k-message chat (gh#143). Show the gap and the provider total so the
        // rows add up to the donut instead of contradicting it.
        val billedUsed = billed ?: 0
        val gap = contextBilledGap(billed, report.total)
        if (gap > 0) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                Text(stringResource(R.string.context_unestimated),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f))
                Text("+" + fmtTokens(gap),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline)
            }
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 2.dp)) {
                Text(stringResource(R.string.context_provider_billed),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f))
                Text(fmtTokens(billedUsed) + (if (report.limit > 0) " / ${fmtTokens(report.limit.toInt())}" else ""),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline)
            }
        }
        Text(stringResource(R.string.context_estimate_note),
            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline,
            modifier = Modifier.padding(top = 6.dp, bottom = 2.dp))
    }
}

/** goose's category names are wire values; a person reads English. An unknown category falls
 *  back to its own name so a future goose category still renders instead of vanishing. */
@Composable
private fun contextCategoryLabel(category: String): String = when (category) {
    "system_prompt" -> stringResource(R.string.context_system_prompt)
    "extension_instructions" -> stringResource(R.string.context_extension_instructions)
    "additional_instructions" -> stringResource(R.string.context_additional_instructions)
    "turn_context" -> stringResource(R.string.context_turn_context)
    "tool_definitions" -> stringResource(R.string.context_tool_definitions)
    "deferred_tools" -> stringResource(R.string.context_deferred_tools)
    "compaction_summary" -> stringResource(R.string.context_compaction_summary)
    "messages" -> stringResource(R.string.context_messages)
    else -> category
}

/** A donut that shows how full the context window is, colored by % used —
 *  green until ~60%, amber through ~90%, red beyond (matches the compacting
 *  coverage of the usage line). `pct` is 0..100. */
@Composable
fun ContextRing(pct: Int, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null) {
    val fraction = (pct / 100f).coerceIn(0f, 1f)
    val track = MaterialTheme.colorScheme.outlineVariant
    val color = when {
        pct >= 90 -> MaterialTheme.colorScheme.error
        pct >= 60 -> MaterialTheme.statusColors.connecting   // amber — nearing compaction
        else -> MaterialTheme.statusColors.online        // green — comfortable
    }
    val base = Modifier
    val m = if (onClick != null) base.clickable(onClick = onClick) else base
    Canvas(m.then(modifier)) {
        val stroke = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round)
        // Full ring = track; the filled arc from 12 o'clock = usage.
        drawArc(color = track, startAngle = -90f, sweepAngle = 360f,
            useCenter = false, style = stroke,
            topLeft = Offset.Zero,
            size = Size(size.width, size.height))
        if (fraction > 0f) {
            drawArc(color = color, startAngle = -90f, sweepAngle = 360f * fraction,
                useCenter = false, style = stroke,
                topLeft = Offset.Zero,
                size = Size(size.width, size.height))
        }
    }
}

/** The mic level, 0..1 — a live "the microphone is actually running" readout. */
@Composable
internal fun LevelBar(level: Float) {
    Box(Modifier.size(width = 64.dp, height = 6.dp)
        .clip(RoundedCornerShape(3.dp))
        .background(MaterialTheme.colorScheme.surfaceVariant)) {
        Box(Modifier.fillMaxHeight()
            .fillMaxWidth(level.coerceIn(0f, 1f))
            .background(MaterialTheme.colorScheme.primary))
    }
}

/** The background-tasks mark: a diamond outline with a solid core.
 *
 *  Drawn rather than borrowed because it is not a Material symbol — the point is to match the
 *  mark the other assistant app uses for live work, and the header glyph and the menu row have
 *  to be recognisably the same thing. One stroke weight, no fill on the outline: at 17dp a
 *  second weight turns into a smudge. */
@Composable
fun BackgroundTasksGlyph(modifier: Modifier = Modifier, tint: Color = Color.Unspecified) {
    val color = if (tint == Color.Unspecified) MaterialTheme.colorScheme.onSurfaceVariant else tint
    Canvas(modifier) {
        val cx = size.width / 2f
        val cy = size.height / 2f
        val stroke = (size.minDimension * 0.09f).coerceAtLeast(1.4f)
        val r = size.minDimension / 2f - stroke / 2f
        fun diamond(radius: Float) = Path().apply {
            moveTo(cx, cy - radius)
            lineTo(cx + radius, cy)
            lineTo(cx, cy + radius)
            lineTo(cx - radius, cy)
            close()
        }
        drawPath(diamond(r), color, style = Stroke(width = stroke, join = StrokeJoin.Round))
        drawPath(diamond(r * 0.33f), color)
    }
}

/** The count on the background-tasks mark, capped at 9+: past that the exact number stops
 *  being readable in a bubble this size, and "there is a lot running" is the honest signal.
 *  Kept pure so the badge's rule is testable without a Compose test. */
internal fun activityCountLabel(count: Int): String = if (count > 9) "9+" else count.toString()

/** A small bubble overlaid on the background-tasks mark. It is drawn OUTSIDE the mark's
 *  clickable Box so the badge never steals a tap and the 28dp header target does not move
 *  when work starts or stops. */
@Composable
internal fun BackgroundTasksCount(
    count: Int,
    size: Dp = 16.dp,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier.size(size)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.primary),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            activityCountLabel(count),
            color = MaterialTheme.colorScheme.onPrimary,
            style = MaterialTheme.typography.labelSmall.copy(
                fontSize = if (size <= 14.dp) 8.sp else 9.sp,
                fontWeight = FontWeight.Bold,
            ),
            maxLines = 1,
        )
    }
}

/** The endpoint a remote chat lives on, as a pill under the chat's name — the same shape the
 *  other assistant app gives "Remote Control", and the reason it is a pill rather than plain
 *  grey text: a bare line reads as a second title, so it gets a chip background to say it is
 *  a tap target about the chat rather than another part of its name.
 *
 *  It is CENTRED under the name (the whole title column, not the text's left edge): the pill
 *  is a badge about the chat, and left-hanging it under a left-aligned name made it look like
 *  a wrapped continuation of the title. Colour only when there is something wrong — a green
 *  chip every time would say nothing, and the connection dot already reports the healthy case.
 */
@Composable
internal fun RoamSubtitle(peer: String, status: String?, onClick: () -> Unit) {
    val state = roamLinkState(status)
    val color = when (state) {
        LinkState.Connected -> MaterialTheme.colorScheme.onSurfaceVariant
        LinkState.Retrying -> MaterialTheme.statusColors.connecting
        LinkState.Down -> MaterialTheme.statusColors.offline
    }
    // Healthy is the quiet surface tint; anything else tints the chip with its own state
    // colour so the pill reads at a glance without having to read the words.
    val chipBackground = when (state) {
        LinkState.Connected -> MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f)
        else -> color.copy(alpha = 0.16f)
    }
    // A colour alone cannot say "cannot connect": while this chat's peer is down, name the
    // phase beside it ("laptop · no reply", "laptop · reconnect 3").
    val label = if (state == LinkState.Connected) peer
        else "$peer · " + (ConnectionManager.roamStatusDetail(status)
            ?: ConnectionManager.roamStatusShort(status)).take(30)
    Row(
        horizontalArrangement = Arrangement.Center,
        modifier = Modifier.fillMaxWidth().padding(top = 1.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .clip(RoundedCornerShape(50))
                .background(chipBackground)
                .clickable(onClick = onClick)
                // 2dp vertical keeps the pill ~20dp tall: small enough to sit under a
                // titleMedium name without crowding it, and the whole row is the target.
                .padding(start = 7.dp, end = 9.dp, top = 2.dp, bottom = 2.dp),
        ) {
            LinkDot(state, dotSize = 6.dp, touchSize = 9.dp)
            Spacer(Modifier.width(4.dp))
            Text(
                label,
                style = MaterialTheme.typography.labelSmall,
                color = color,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** One measurement of what the transcript's END is doing: how many rows there are, how tall
 *  the viewport is, and — when a reply is streaming — that row's id and measured height.
 *  A data class so [androidx.compose.runtime.snapshotFlow] conflates equal frames instead of
 *  emitting for every unrelated layout pass. The streaming row's height is part of it because
 *  a row that grows moves the end without changing the count or the viewport. */
internal data class EndFrame(
    val count: Int,
    val viewport: Int,
    val streamId: Long?,
    val size: Int,
)

/** What a finger takes hold of when the list is grabbed: the live reply as it stands, its
 *  already-held text unchanged (re-capturing would re-freeze it at the newest token and move
 *  the text under the reader), and nothing at all when no reply is in flight — an idle chat
 *  needs no freeze, so scrolling back through it keeps rendering in full.
 *
 *  This is the ONLY way a hold is created. The follower used to capture one whenever it
 *  unpinned itself, which is how a reply that outgrew a screen stopped arriving for a reader
 *  who was watching it, and how a reply that STARTED while the reader was scrolled away got
 *  frozen at its first chunk. */
internal fun holdAt(
    streamingRowId: Long?,
    held: Pair<Long, String>?,
    textOf: (Long) -> String?,
): Pair<Long, String>? {
    val id = streamingRowId ?: return held
    if (held?.first == id) return held
    // A row with nothing written yet has nothing to hold still, and freezing it there would
    // make the whole reply arrive in one jump at the end.
    return textOf(id)?.takeIf { it.isNotEmpty() }?.let { id to it }
}

/** Whether a turn ending lets go of the hold: `streamingRowId` is null and the reader is at the
 *  bottom, i.e. is not sitting on held text. A reader who scrolled away keeps the row frozen
 *  where they left it, so a finished reply never reflows under someone reading its start. */
internal fun releaseHold(streamingRowId: Long?, atBottom: Boolean): Boolean =
    streamingRowId == null && atBottom

/** A reader's place in ONE chat, encoded as a saveable string (only primitive types survive
 *  `rememberSaveable` across process death). Index 0/offset 0 is the bottom of this reversed
 *  list; anything else is history and must NOT be followed to the end on restore. */
internal data class ReadingPosition(val index: Int, val offset: Int) {
    val atBottom: Boolean get() = index == 0 && offset == 0

    internal fun encode(): String = "$index:$offset"

    companion object {
        fun decode(encoded: String?): ReadingPosition? {
            val parts = encoded?.split(':') ?: return null
            if (parts.size != 2) return null
            val index = parts[0].toIntOrNull() ?: return null
            val offset = parts[1].toIntOrNull() ?: return null
            return if (index >= 0 && offset >= 0) ReadingPosition(index, offset) else null
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(cm: ConnectionManager, nav: NavController, onOpenDrawer: () -> Unit) {
    val ctx = LocalContext.current
    // Which wire carries the chat on screen, and what the dot should say about it. Both are
    // read from snapshot state, so the dot follows the connection without the app bar having
    // to re-derive anything: a roam-owned chat reports ITS endpoint, everything else reports
    // the main connection.
    val roamPeer = ConnectionManager.roamPeer(cm.currentSession.value)
    val link = if (roamPeer != null) roamLinkState(cm.roamStatus[roamPeer])
               else mainLinkState(cm.online.value, cm.autoRetrying.value, cm.linkFailed.value)
    var showSchedule by remember { mutableStateOf(false) }
    var showContextDetail by remember { mutableStateOf(false) }
    var showTurnLog by remember { mutableStateOf(false) }
    // The chat's work lanes (sub-agents + running calls), opened from the header badge.
    var showActivity by remember { mutableStateOf(false) }
    // The chat's "…" menu (background tasks + the session actions the drawer's long-press
    // used to own). A sheet with the chat's own name as its header, so the menu says which
    // chat it is about even when the drawer behind it is showing a different one.
    var showChatMenu by remember { mutableStateOf(false) }
    // Debug diagnostics (Settings → Experimental, default OFF): the turn log and the
    // live turn-state readout both expose internal state rather than conversation.
    val debugTools = cm.store.debugTools
    // Assistant health from last-briefing recency (briefings run hourly 7 AM–10 PM). Green = fresh,
    // yellow = late, red = stale/never. Overnight the gap grows to ~9h and that's still healthy.
    val lastBriefing = cm.store.lastBriefingAt
    val briefingAgo = if (lastBriefing > 0)
        relativeTime(java.time.Instant.ofEpochMilli(lastBriefing).toString()) else "none yet"
    val briefingAgeMin = if (lastBriefing > 0) (System.currentTimeMillis() - lastBriefing) / 60000 else Long.MAX_VALUE
    val briefingActiveHrs = java.time.ZonedDateTime.now().hour in 7..22
    val briefingHealthy = lastBriefing > 0 &&
        (if (briefingActiveHrs) briefingAgeMin <= 90 else briefingAgeMin <= 12 * 60)
    val briefingLate = lastBriefing > 0 && !briefingHealthy &&
        (if (briefingActiveHrs) briefingAgeMin <= 180 else briefingAgeMin <= 15 * 60)
    var hintDismissed by remember { mutableStateOf(cm.store.assistantHintSeen) }
    // rememberSaveable so a rotation/dark-mode recreate doesn't wipe the typed draft.
    var input by rememberSaveable { mutableStateOf("") }
    // Hoisted to ConnectionManager so picked images survive recreation (see draftAttachments).
    val attachments = cm.draftAttachments
    // A NEW chat opens with an empty box. `input` is `rememberSaveable`, and starting a chat
    // while already on this screen pops and re-pushes the SAME route — Compose reuses the
    // composition slot, so the holder (and the half-typed message with it) came straight back:
    // the "new" chat was born with the previous one's draft. The counter is the explicit
    // signal, consumed exactly once so a rotation cannot eat a draft you are still writing.
    //
    // This effect is declared BEFORE the handoff below on purpose: a thread chat is created
    // and prefilled in the same gesture (open the thread, type its opening line), and effects
    // run in composition order, so clearing first and prefilling second is what makes the
    // prefill survive.
    var handledFreshChat by rememberSaveable { mutableStateOf(0) }
    LaunchedEffect(cm.freshChatSeq.value) {
        val seq = cm.freshChatSeq.value
        if (seq != handledFreshChat) {
            handledFreshChat = seq
            input = ""
            attachments.clear()
            cm.draftFiles.clear()
        }
    }
    // A handoff from My Day ("discuss this item") arrives as a prefilled line, not a sent
    // prompt: the assistant needs the item id in the conversation, the user needs to finish
    // the sentence. One-shot — consumed on entry so it cannot resurface on a later visit.
    //
    // The value is an INSTRUCTION about this chat's box, not a hint: an EMPTY one means
    // "start clean", which is what opening a thread chat sends. The old `if (input.isBlank())`
    // made the empty case a no-op, so the previous chat's draft (typically the "About item …"
    // line) came straight back into a brand-new thread — read as the app re-typing your prompt.
    LaunchedEffect(cm.pendingDraft.value) {
        cm.pendingDraft.value?.let { pending ->
            cm.pendingDraft.value = null
            input = pending
        }
    }
    // The reader's place is per chat AND survives rotation. rememberSaveable keeps the map;
    // the list state itself is keyed on the session so switching chats cannot inherit the
    // previous chat's scroll offset. Disposal writes the position just before the key (and
    // therefore the state object) changes; rotation disposes the whole composition.
    val savedPositions = rememberSaveable(saver = stringValuesSaver()) {
        mutableStateMapOf<String, String>()
    }
    val sessionKey = cm.currentSession.value.orEmpty()
    // A chat opened from a notification starts at its newest message (see
    // ConnectionManager.openAtNewest), whatever place was saved for it.
    val atNewest = sessionKey.isNotEmpty() && cm.openAtNewest.value == sessionKey
    val restore = ReadingPosition.decode(savedPositions[sessionKey])?.takeUnless { atNewest }
        ?: ReadingPosition(0, 0)
    val listState = remember(sessionKey) { LazyListState(restore.index, restore.offset) }
    DisposableEffect(sessionKey) {
        onDispose {
            savedPositions[sessionKey] = ReadingPosition(
                listState.firstVisibleItemIndex, listState.firstVisibleItemScrollOffset).encode()
        }
    }
    // Leaving the chat closes the mic: conversation mode must not keep recording in the
    // background (or after a navigate-away).
    DisposableEffect(Unit) { onDispose { cm.stopConversation() } }

    // MULTI-select, and every pick APPENDS: three photos used to be three trips through a
    // single-select picker. The bound is ours, not the platform's — images ride the prompt
    // inline, so an unbounded pick is an unbounded prompt (gh #51).
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(10)
    ) { uris: List<Uri> ->
        uris.forEach { uri -> readImage(ctx, uri)?.let(attachments::add) }
    }

    // Camera capture (the "camera square" in the + sheet). The system camera writes a
    // full-size JPEG through a FileProvider into our cache. TakePicturePreview — the old
    // path — only hands back a thumbnail, which is null on many devices, so the shot
    // never reached the chat. With a real output URI the camera app closes itself once
    // it has written the file, and the `false` result means the user backed out.
    // The CAMERA permission must be granted to US first: launching revoked crashes with
    // SecurityException ("Permission Denial … with revoked permission").
    var captureUri by remember { mutableStateOf<Uri?>(null) }
    val cameraLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.TakePicture()
    ) { ok: Boolean ->
        val uri = captureUri
        captureUri = null
        if (ok && uri != null) readImage(ctx, uri)?.let(attachments::add)
    }
    fun openCamera() {
        // A fresh file per shot: the URI is what the camera app writes to, and the name
        // must carry a real image extension (readImage sniffs the mime from it).
        val dir = java.io.File(ctx.cacheDir, "captures").apply { mkdirs() }
        val file = java.io.File(dir, "capture-${System.currentTimeMillis()}.jpg")
        val uri = androidx.core.content.FileProvider.getUriForFile(
            ctx, "${ctx.packageName}.fileprovider", file)
        captureUri = uri
        cameraLauncher.launch(uri)
    }
    val cameraPerm = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted -> if (granted) openCamera() else captureUri = null }
    fun launchCamera() {
        if (androidx.core.content.ContextCompat.checkSelfPermission(
                ctx, android.Manifest.permission.CAMERA) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED) {
            openCamera()
        } else {
            cameraPerm.launch(android.Manifest.permission.CAMERA)
        }
    }

    // Generic file attach (the "Files square"): text files become text blocks, the rest blobs.
    val filePicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        uri ?: return@rememberLauncherForActivityResult
        val name = runCatching {
            ctx.contentResolver.query(uri, null, null, null, null)?.use { c ->
                val i = c.getColumnIndex(android.provider.OpenableColumns.DISPLAY_NAME)
                if (i >= 0) c.getString(i) else null
            }
        }.getOrNull() ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        // Persist the read grant: the send may be QUEUED behind a running turn,
        // and a transient grant dies with the activity. Without this a queued
        // message's upload would fail to open its own file.
        runCatching {
            ctx.contentResolver.takePersistableUriPermission(
                uri, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        readFile(ctx, uri, name)?.let(cm.draftFiles::add)
    }
    var showComposer by remember { mutableStateOf(false) }
    var showModelSheet by remember { mutableStateOf(false) }

    // Content shared into Goose from another app — append (don't clobber an in-progress draft).
    LaunchedEffect(cm.pendingShareText.value) {
        cm.pendingShareText.value?.let { input = (input.trim() + " " + it).trim(); cm.pendingShareText.value = null }
    }
    LaunchedEffect(cm.pendingShareImages.size) {
        if (cm.pendingShareImages.isNotEmpty()) {
            attachments.addAll(cm.pendingShareImages); cm.pendingShareImages.clear()
        }
    }

    val currentModel = cm.config.value.firstOrNull { it.id == "model" }?.currentValue ?: ""
    var showVisionWarn by remember { mutableStateOf(false) }

    val ui = ChatUiState(link, roamPeer, debugTools,
        ChatBriefing(briefingAgo, briefingHealthy, briefingLate, lastBriefing), currentModel)
    // FOLLOWING is a mode, and it is the only thing that keeps a chat at its bottom.
    // Hoisted here (with the reading position) so the transcript's follower can be a child
    // without losing the scroll-through-sessions memory on rotation or navigation.
    var follow by remember(sessionKey) {
        mutableStateOf(atNewest ||
            (ReadingPosition.decode(savedPositions[sessionKey]) ?: ReadingPosition(0, 0)).atBottom)
    }
    // Consume the notification's "start at the newest message": forget the saved place
    // (the transcript's own restore reads it) and, when this chat was already on screen
    // and scrolled up, go to the bottom and follow.
    LaunchedEffect(sessionKey, cm.openAtNewest.value) {
        if (sessionKey.isNotEmpty() && cm.openAtNewest.value == sessionKey) {
            savedPositions.remove(sessionKey)
            cm.openAtNewest.value = null
            listState.scrollToItem(0)
            follow = true
        }
    }
    // A row the reader asked to be taken to (an advisor review names the turn it advises).
    // The transcript resolves the id against its own list, then clears it.
    var jumpTo by remember(sessionKey) { mutableStateOf<Long?>(null) }
    fun reallySend() {
        // Sending is the reader asking to see the reply: follow it even if they had scrolled
        // up to re-read something first. (The desktop pins on send for the same reason.)
        follow = true
        // Snapshot the draft, then CLEAR it BEFORE handing it over. `cm.send` ends up
        // synchronously decoding/resizing every image (the core's image policy), so on a
        // image-carrying send it blocks this frame: whatever runs after it cannot paint until
        // the rescale is done, and a second tap on an unchanged Send button got there first
        // (gh #53 — it read Stop and stopped the turn that had just started). Clearing first
        // means the composer is already empty when the frame is drawn, so the button becomes
        // Stop (and its press becomes Stop) whether or not the send returns quickly.
        val text = input.trim()
        val imgs = attachments.toList()
        val files = cm.draftFiles.toList()
        input = ""
        attachments.clear()
        cm.draftFiles.clear()
        cm.send(text, imgs, files)
    }
    fun doSend() {
        if (input.isBlank() && attachments.isEmpty() && cm.draftFiles.isEmpty()) return
        // Sending images to a non-vision model (esp. LocalAI without mmproj) hangs the session.
        // The heuristic is a name-substring guess and gets it wrong (it missed Qwen3.6-35B-A3B,
        // which reads images fine); the user's own past answer for this exact model overrides it.
        if (attachments.isNotEmpty() && !isLikelyVisionModel(currentModel) &&
            !cm.store.visionOk(currentModel)) { showVisionWarn = true; return }
        reallySend()
    }

    // Background RPC failures surface as a toast, not a transcript bubble — the chat is
    // not where a failed sidebar refresh belongs.
    val bgCtx = LocalContext.current
    LaunchedEffect(cm.backgroundNotice.value) {
        cm.backgroundNotice.value?.let {
            Toast.makeText(bgCtx, it.take(200), Toast.LENGTH_SHORT).show()
            cm.backgroundNotice.value = null
        }
    }

    // A session export hands the JSON to the system share sheet — files app, Drive, whatever
    // the user points it at. Text share deliberately: no FileProvider plumbing needed.
    LaunchedEffect(cm.exportData.value) {
        cm.exportData.value?.let { data ->
            val intent = android.content.Intent(android.content.Intent.ACTION_SEND).apply {
                type = "application/json"
                putExtra(android.content.Intent.EXTRA_TEXT, data)
            }
            bgCtx.startActivity(android.content.Intent.createChooser(intent, "Export session"))
            cm.exportData.value = null
        }
    }

    ChatOverlays(
        cm = cm,
        ctx = ctx,
        ui = ui,
        showActivity = showActivity,
        showChatMenu = showChatMenu,
        showComposer = showComposer,
        showModelSheet = showModelSheet,
        showVisionWarn = showVisionWarn,
        showTurnLog = showTurnLog && debugTools,
        showSchedule = showSchedule,
        onDismissActivity = { showActivity = false },
        onDismissChatMenu = { showChatMenu = false },
        onChatMenuActivity = { showChatMenu = false; showActivity = true },
        onCamera = { launchCamera() },
        onPhotos = { picker.launch(PickVisualMediaRequest(
            ActivityResultContracts.PickVisualMedia.ImageOnly)) },
        onFiles = { filePicker.launch(arrayOf("*/*")) },
        onDismissComposer = { showComposer = false },
        onComposerActivity = { showActivity = true },
        onDismissModelSheet = { showModelSheet = false },
        onDismissVisionWarn = { showVisionWarn = false },
        onConfirmVisionSend = {
            showVisionWarn = false
            cm.store.markVisionOk(currentModel)   // remember: don't ask again for THIS model
            reallySend()
        },
        onDismissTurnLog = { showTurnLog = false },
        onDismissSchedule = { showSchedule = false },
    )
    // --- pinned MCP-App end drawer ------------------------------------------
    // Per-session dock: one pinned app (ConnectionManager.pinnedApps). The docked pane is the
    // ONLY live view of a pinned app — its transcript bubble collapses to a slim bar — so this
    // never doubles WebViews for one template.
    var showPinned by remember { mutableStateOf(false) }
    val session = cm.currentSession.value
    val pins = if (session != null) cm.pinnedApps[session] else null
    val pinCount = if (pins.isNullOrEmpty()) 0 else 1
    LaunchedEffect(session, pins) { cm.ensurePinnedLoaded() }
    LaunchedEffect(pinCount) { if (pinCount == 0) showPinned = false }
    // Tell the shell a full-surface overlay is up so it suspends the main drawer's swipe
    // gesture — a scroll in the dock's WebView otherwise flings the left menu open over it.
    LaunchedEffect(showPinned) { cm.pinnedDockOpen.value = showPinned }
    DisposableEffect(Unit) { onDispose { cm.pinnedDockOpen.value = false } }

    Scaffold(topBar = {
        ChatTopBar(
            cm = cm,
            nav = nav,
            onOpenDrawer = onOpenDrawer,
            ui = ui,
            showContextDetail = showContextDetail,
            onToggleContextDetail = {
                showContextDetail = !showContextDetail
                if (showContextDetail) cm.requestContextReport()
            },
            onShowSchedule = { showSchedule = true },
            onShowActivity = { showActivity = true },
            onShowChatMenu = { showChatMenu = true },
            onShowTurnLog = { showTurnLog = true },
        )
    }) { pad ->
        Box(Modifier.padding(pad).fillMaxSize()) {
            Column(Modifier.padding(horizontal = 12.dp).fillMaxSize()) {
                if (cm.onAssistant && !hintDismissed) AssistantHint {
                    hintDismissed = true; cm.store.assistantHintSeen = true
                }
                // The Assistant chat carries the board: what needs him, what is being
                // worked on, what is waiting on others. The full list is one tap deeper.
                if (cm.onAssistant) {
                    AssistantBoard(cm, onAll = { nav.navigate("myday") { launchSingleTop = true } })
                }
                // A thread chat carries its thread with it: what is open under this
                // label, and what has been handed over, painted above the conversation
                // instead of left to a tool call the user cannot see.
                cm.currentThreadLabel?.let { label -> ThreadPanel(cm, label) }
                if (cm.itemCached.value) {
                    Text(
                        text = "Cached transcript · updating…",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                    )
                }
                ChatTranscript(
                    cm = cm,
                    listState = listState,
                    sessionKey = sessionKey,
                    follow = follow,
                    onFollowChange = { follow = it },
                    savedPositions = savedPositions,
                    ui = ui,
                    pins = pins,
                    jumpTo = jumpTo,
                    onJumped = { jumpTo = null },
                )
                ChatComposer(
                    cm = cm,
                    input = input,
                    onInputChange = { input = it },
                    onShowComposer = { showComposer = true },
                    onShowModelSheet = { showModelSheet = true },
                    onSend = { doSend() },
                    delegateStrip = { ChatDelegateStrip(cm, listState) },
                )
            }
            PinnedDock(cm, session, pins, pinCount, showPinned) { showPinned = it }
        }
    }
}

/**
 * One parked message, sitting above the composer. It slides up into place, so the queue reads
 * as "these are waiting behind the reply on screen" rather than as a number.
 *
 * Two ways out, deliberately: promote it into the running turn (steer — only while a live run
 * id exists and the message is text-only, because a steer carries no blocks) or drop it. The
 * steer is a REDIRECT of the answer being written, so it is never what pressing send does.
 */
@Composable
internal fun QueuedSendCard(
    q: ConnectionManager.QueuedSend,
    canSteer: Boolean,
    offline: Boolean,
    onSteer: () -> Unit,
    onCancel: () -> Unit,
) {
    // AnimatedVisibility does not animate its INITIAL state, so mount hidden and flip in the
    // same frame — that is what makes the card slide up instead of popping in.
    val reveal = remember { MutableTransitionState(false).apply { targetState = true } }
    AnimatedVisibility(
        visibleState = reveal,
        enter = slideInVertically(initialOffsetY = { it }) + fadeIn(),
        exit = shrinkVertically() + fadeOut(),
    ) {
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)),
            modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
        ) {
            Row(
                Modifier.padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(
                        q.text.ifBlank { "Attachment" },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Surface(
                            shape = RoundedCornerShape(50),
                            color = MaterialTheme.colorScheme.secondaryContainer,
                        ) {
                            Text(
                                "Queued",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                            )
                        }
                        // Say WHY it is waiting. "will send when this turn finishes" is a lie
                        // when there is no wire — that turn can never finish — which is how a
                        // user came to believe their stop messages had been delivered.
                        val note = when {
                            q.steering -> "steering this turn…"
                            offline -> "not connected — sends when it reconnects"
                            q.attachments > 0 -> "with attachment — sends when this turn ends"
                            else -> "sends when this turn ends"
                        }
                        Text(
                            " · " + note,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                // A steer in flight keeps the card: the row is only cleared when the core
                // echoes its text into the transcript (or the turn ends and it reverts to
                // queued). Removing it on the tap hid whether the steer was even pending, and
                // a failed one took the text with it (gh #54) — so the card stays, says
                // "steering…", and takes no further taps until it resolves either way.
                if (q.steering) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Text(
                        "steering…",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.padding(horizontal = 8.dp),
                    )
                } else {
                    TextButton(
                        onClick = onSteer,
                        enabled = canSteer,
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                    ) {
                        Text("Steer", style = MaterialTheme.typography.labelLarge)
                    }
                }
                IconButton(
                    onClick = onCancel,
                    enabled = !q.steering,
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(
                        Icons.Filled.Close,
                        contentDescription = "discard queued message",
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

/** Right-hand dock for this session's pinned MCP app. Opened from an edge tab rather than a
 *  screen-edge swipe: on gesture-nav Android the right edge IS the system Back gesture, so an
 *  edge swipe would fight the OS. The docked pane renders the one live view of the pinned app;
 *  its transcript bubble collapses to a bar. */
@Composable
private fun BoxScope.PinnedDock(
    cm: ConnectionManager,
    session: String?,
    pins: String?,
    count: Int,
    open: Boolean,
    onOpenChange: (Boolean) -> Unit,
) {
    if (session == null || count == 0) return
    if (!open) {
        Surface(
            color = MaterialTheme.colorScheme.secondaryContainer,
            shape = RoundedCornerShape(topStart = 14.dp, bottomStart = 14.dp),
            tonalElevation = 3.dp,
            modifier = Modifier.align(Alignment.CenterEnd).clickable { onOpenChange(true) },
        ) {
            Column(Modifier.padding(horizontal = 7.dp, vertical = 14.dp),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(Icons.Filled.PushPin, contentDescription = "open pinned apps",
                    modifier = Modifier.size(18.dp))
                Text("$count", style = MaterialTheme.typography.labelSmall)
            }
        }
    }
    AnimatedVisibility(visible = open, enter = fadeIn(), exit = fadeOut()) {
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.4f))
            .clickable { onOpenChange(false) })
    }
    AnimatedVisibility(
        visible = open,
        enter = slideInHorizontally(initialOffsetX = { it }) + fadeIn(),
        exit = slideOutHorizontally(targetOffsetX = { it }) + fadeOut(),
        modifier = Modifier.align(Alignment.CenterEnd),
    ) {
        Surface(color = MaterialTheme.colorScheme.surface, tonalElevation = 4.dp,
            modifier = Modifier.fillMaxHeight().fillMaxWidth(0.94f).widthIn(max = 520.dp)) {
            // Tight edges: the pane is the point, so the header is a 34dp strip and the side
            // padding is minimal. No verticalScroll — the pane fills the body and scrolls
            // internally only when the template is taller than the screen.
            Column(Modifier.fillMaxSize().padding(start = 6.dp, end = 6.dp, bottom = 6.dp)) {
                Row(Modifier.fillMaxWidth().height(34.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("Pinned", style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier.weight(1f).padding(start = 8.dp))
                    IconButton(onClick = { onOpenChange(false) }, modifier = Modifier.size(32.dp)) {
                        Icon(Icons.Filled.Close, contentDescription = "close", modifier = Modifier.size(18.dp))
                    }
                }
                pins?.takeIf { it.isNotEmpty() }?.let { key ->
                    cm.pinnedMessage(key)?.let { m -> PinnedAppPane(m) { cm.unpinApp() } }
                }
            }
        }
    }
}

/** Slim grabber between the transcript and the composer. Drag it UP to reload the chat:
 *  past the first stop it fetches only what changed, past the second it replays the whole
 *  chat from the server (see [reloadPullAction]); a hold is the full reload too, and a tap
 *  or a short drag jumps to the newest message. A dedicated handle rather than a list-edge
 *  swipe: the transcript is reverseLayout, where an upward drag is ordinary scroll-back. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ReloadHandle(
    hint: String?,
    atBottom: Boolean,
    onChanges: () -> Unit,
    onFull: () -> Unit,
    onTail: () -> Unit,
) {
    val density = LocalDensity.current
    val threshold = with(density) { 44.dp.toPx() }
    var drag by remember { mutableStateOf(0f) }
    // The latest values for the gesture's callbacks, which are installed once.
    val bottom by rememberUpdatedState(atBottom)
    val action = reloadPullAction(drag, threshold, atBottom)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 18.dp)
            .pointerInput(Unit) {
                detectVerticalDragGestures(
                    onDragEnd = {
                        when (reloadPullAction(drag, threshold, bottom)) {
                            ReloadPull.FULL -> onFull()
                            ReloadPull.CHANGES -> onChanges()
                            ReloadPull.TAIL -> onTail()
                            ReloadPull.NONE -> {}
                        }
                        drag = 0f
                    },
                    onDragCancel = { drag = 0f },
                    onVerticalDrag = { change, amount ->
                        drag = (drag + amount).coerceIn(-threshold * (FULL_RELOAD_PULL_FACTOR + 0.4f), 0f)
                        change.consume()
                    },
                )
            }
            .combinedClickable(
                onClick = { onTail() },
                onLongClick = { onFull() },
            ),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        val color = when (action) {
            ReloadPull.FULL -> MaterialTheme.colorScheme.tertiary
            ReloadPull.CHANGES -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.outlineVariant
        }
        Box(
            Modifier
                .padding(vertical = 4.dp)
                .width(
                    when (action) {
                        ReloadPull.FULL -> 80.dp
                        ReloadPull.CHANGES -> 56.dp
                        else -> 34.dp
                    }
                )
                .height(4.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(color)
        )
        val label = reloadPullLabel(drag, threshold, atBottom, hint)
        if (label != null) {
            Text(
                label,
                style = MaterialTheme.typography.labelSmall,
                color = if (action == ReloadPull.FULL || action == ReloadPull.CHANGES) color
                        else MaterialTheme.colorScheme.outline,
                modifier = Modifier.padding(bottom = 2.dp),
            )
        }
    }
}

/** Tool-approval bottom sheet. Options come straight from goose (allow/reject × once/always). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PermissionSheet(
    req: AcpEvent.Permission,
    ownerLabel: String? = null,
    onChoose: (String?) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = { onChoose(null) }) {
        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
            Text(stringResource(R.string.allow_tool), style = MaterialTheme.typography.titleLarge)
            // Which chat/wire is asking: the core stamps owner + session id on the request,
            // because a roam peer can ask while the main chat is on screen (and vice versa).
            if (!ownerLabel.isNullOrBlank()) {
                Spacer(Modifier.height(2.dp))
                Text(ownerLabel, style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Spacer(Modifier.height(6.dp))
            Text(req.title, style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.primary)
            if (req.detail.isNotBlank()) {
                Spacer(Modifier.height(4.dp))
                // Cap + internally scroll: a big tool call's rawInput (e.g. a large `write` body)
                // must never grow this box past a fixed height, or it pushes the allow/deny buttons
                // below the sheet's visible/reachable area on the phone.
                Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.fillMaxWidth()) {
                    Text(req.detail, style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier
                            .heightIn(max = 220.dp)
                            .verticalScroll(rememberScrollState())
                            .padding(10.dp))
                }
            }
            Spacer(Modifier.height(16.dp))
            req.options.forEach { opt ->
                val reject = opt.kind.startsWith("reject")
                if (reject) {
                    OutlinedButton(onClick = { onChoose(opt.optionId) },
                        modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp)) { Text(prettyOption(opt.label)) }
                } else {
                    Button(onClick = { onChoose(opt.optionId) },
                        modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp)) { Text(prettyOption(opt.label)) }
                }
            }
        }
    }
}

/** The advisor's review of the turn that just ended.
 *
 *  Not a chat bubble on purpose: the review is about the turn, and a bubble would be
 *  replayed into the conversation and re-sent to the model as history — so it lives
 *  outside `messages` entirely and disappears when the next turn starts.
 */
/** The badge an advisor note wears: its severity, coloured so the eye finds `blocker` first. */
@Composable
private fun SeverityBadge(severity: String) {
    val colour = when (severity) {
        "blocker" -> MaterialTheme.colorScheme.error
        "nit" -> MaterialTheme.colorScheme.outline
        else -> MaterialTheme.colorScheme.primary
    }
    Text(
        severity.uppercase(),
        style = MaterialTheme.typography.labelSmall,
        color = colour,
        maxLines = 1,
        modifier = Modifier.widthIn(min = 56.dp),
    )
}

/** The notes of one review: a severity badge and the line, in the advisor's order. */
@Composable
private fun AdvisorNotes(notes: List<ConnectionManager.AdvisorNote>) {
    Column(Modifier.fillMaxWidth()) {
        notes.forEach { note ->
            Row(Modifier.fillMaxWidth().padding(vertical = 1.dp)) {
                SeverityBadge(note.severity)
                Spacer(Modifier.width(2.dp))
                Text(note.text, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

/** One advisor note, drawn as a row in the stream: small, quiet, and badged so it reads as the
 *  advisor's and not the assistant's. There is no card and no panel — the note is a message that
 *  arrived, and it scrolls with the ones around it (docs/ADVISOR.md). */
@Composable
fun AdvisorInStreamRow(message: ChatMessage) {
    val colour = when (message.advisorSeverity) {
        "blocker" -> MaterialTheme.colorScheme.error
        "nit" -> MaterialTheme.colorScheme.outline
        else -> MaterialTheme.colorScheme.primary
    }
    Row(
        Modifier.fillMaxWidth().padding(vertical = 2.dp, horizontal = 4.dp),
        verticalAlignment = Alignment.Top,
    ) {
        // The gutter marker: the same accent the tool chips carry, so the row reads as
        // "something the system said" rather than as part of the reply.
        Box(
            Modifier
                .padding(top = 3.dp, end = 8.dp)
                .size(width = 3.dp, height = 28.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(colour),
        )
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    Icons.Filled.FactCheck,
                    contentDescription = null,
                    modifier = Modifier.size(13.dp),
                    tint = colour,
                )
                Spacer(Modifier.width(4.dp))
                Text(
                    "Advisor",
                    style = MaterialTheme.typography.labelSmall,
                    color = colour,
                )
                if (message.advisorSeverity.isNotEmpty()) {
                    Spacer(Modifier.width(6.dp))
                    Text(
                        message.advisorSeverity.uppercase(),
                        style = MaterialTheme.typography.labelSmall,
                        color = colour,
                    )
                }
            }
            Spacer(Modifier.height(2.dp))
            Text(
                message.text,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** mapSaver adapters for the form's two maps: only primitive values survive a Bundle, so
 *  the state maps themselves are rebuilt on restore rather than remembered as objects. */
// A Map is NOT Bundle-saveable: rememberSaveable's registry rejects it at
// composition with "{} cannot be saved using the current SaveableStateRegistry",
// which crashed every chat open. Save a Bundle (two parallel arrays) instead.
private fun stringValuesSaver() = androidx.compose.runtime.saveable.Saver<
        androidx.compose.runtime.snapshots.SnapshotStateMap<String, String>, android.os.Bundle>(
    save = { state ->
        android.os.Bundle().apply {
            putStringArray("keys", state.keys.toTypedArray())
            putStringArray("values", state.values.toTypedArray())
        }
    },
    restore = { raw ->
        val keys = raw.getStringArray("keys") ?: emptyArray()
        val values = raw.getStringArray("values") ?: emptyArray()
        mutableStateMapOf<String, String>().apply {
            keys.zip(values).forEach { (k, v) -> put(k, v) }
        }
    },
)

private fun booleanValuesSaver() = androidx.compose.runtime.saveable.Saver<
        androidx.compose.runtime.snapshots.SnapshotStateMap<String, Boolean>, android.os.Bundle>(
    save = { state ->
        android.os.Bundle().apply {
            putStringArray("keys", state.keys.toTypedArray())
            putBooleanArray("values", BooleanArray(state.size) { i -> state.values.elementAt(i) })
        }
    },
    restore = { raw ->
        val keys = raw.getStringArray("keys") ?: emptyArray()
        val values = raw.getBooleanArray("values") ?: BooleanArray(0)
        mutableStateMapOf<String, Boolean>().apply {
            keys.zip(values.toList()).forEach { (k, v) -> put(k, v) }
        }
    },
)

/** Required numeric fields must PARSE, not merely be non-blank: "abc" used to enable Submit
 *  and then vanish from the answer map (toDoubleOrNull returned null), so the tool received
 *  a missing key instead of a validation error. Pure so the rule is testable on the JVM. */
internal fun elicitationComplete(
    fields: List<AcpEvent.ElicitField>,
    text: Map<String, String>,
): Boolean = fields.filter { it.required }.all { f ->
    when (f.type) {
        "boolean" -> true
        "number", "integer" -> text[f.name]?.toDoubleOrNull() != null
        else -> !text[f.name].isNullOrBlank()
    }
}

/** The wire values a submitted form sends, built in one place so validation and submission
 *  cannot disagree about which fields are present. */
internal fun elicitationValues(
    fields: List<AcpEvent.ElicitField>,
    text: Map<String, String>,
    bools: Map<String, Boolean>,
): Map<String, JsonPrimitive> = buildMap {
    fields.forEach { f ->
        when {
            f.type == "boolean" -> put(f.name, JsonPrimitive(bools[f.name] ?: false))
            f.type == "number" || f.type == "integer" -> text[f.name]?.toDoubleOrNull()?.let { n ->
                put(f.name, if (f.type == "integer") JsonPrimitive(n.toLong()) else JsonPrimitive(n))
            }
            else -> text[f.name]?.takeIf { it.isNotBlank() }
                ?.let { put(f.name, JsonPrimitive(it)) }
        }
    }
}

/** Form elicitation (MCP/ACP): a tool asked for structured input. Renders the requested
 *  schema as native controls — switch for booleans, choice chips for enums, keyboard-typed
 *  fields otherwise — and answers accept/decline/cancel. Dismissing the sheet cancels. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ElicitationSheet(
    e: AcpEvent.Elicitation,
    ownerLabel: String? = null,
    onAccept: (Map<String, kotlinx.serialization.json.JsonPrimitive>) -> Unit,
    onDecline: () -> Unit,
    onCancel: () -> Unit,
) {
    // A form is a request the server is waiting on: rotation (or dark-mode recreate) must
    // not wipe half-filled values and leave the request parked with no way to answer it.
    // Keyed by requestKey so a NEW request starts clean even in the same composition.
    val text = rememberSaveable(e.requestKey, saver = stringValuesSaver()) {
        mutableStateMapOf<String, String>()
    }
    val bools = rememberSaveable(e.requestKey, saver = booleanValuesSaver()) {
        mutableStateMapOf<String, Boolean>()
    }
    ModalBottomSheet(onDismissRequest = onCancel) {
        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)
            .verticalScroll(rememberScrollState())) {
            if (!ownerLabel.isNullOrBlank()) {
                Text(ownerLabel, style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(4.dp))
            }
            Text(e.title.ifBlank { "Input requested" }, style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(4.dp))
            Text(e.message, style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            e.fields.forEach { f ->
                Spacer(Modifier.height(14.dp))
                when {
                    f.type == "boolean" -> Row(verticalAlignment = Alignment.CenterVertically) {
                        Switch(checked = bools[f.name] ?: false,
                            onCheckedChange = { bools[f.name] = it })
                        Spacer(Modifier.width(10.dp))
                        Text(f.title, style = MaterialTheme.typography.bodyLarge)
                    }
                    f.options.isNotEmpty() -> Column {
                        Text(f.title + if (f.required) " *" else "",
                            style = MaterialTheme.typography.labelLarge)
                        Spacer(Modifier.height(4.dp))
                        // One choice PER LINE, full width, label wrapping: the chips used to
                        // sit in a horizontal scroller, so long option labels (ask_user folds
                        // each option's description into its title) pushed the later choices
                        // off-screen behind a sideways swipe inside a vertically scrolling
                        // sheet (gh#137). A radio row is also the honest control for a
                        // one-of-N field.
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            f.options.forEach { c ->
                                val selected = text[f.name] == c.value
                                Row(
                                    Modifier.fillMaxWidth()
                                        .selectable(
                                            selected = selected,
                                            onClick = { text[f.name] = c.value },
                                            role = Role.RadioButton,
                                        ),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    RadioButton(selected = selected, onClick = null)
                                    Spacer(Modifier.width(4.dp))
                                    Text(c.label, style = MaterialTheme.typography.bodyMedium,
                                        modifier = Modifier.weight(1f))
                                }
                            }
                        }
                        val optionDescription = f.options
                            .firstOrNull { it.value == text[f.name] }?.description.orEmpty()
                        if (optionDescription.isNotBlank()) {
                            Spacer(Modifier.height(4.dp))
                            Text(optionDescription, style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    else -> OutlinedTextField(
                        text[f.name] ?: "", { text[f.name] = it }, singleLine = true,
                        label = { Text(f.title + if (f.required) " *" else "") },
                        supportingText = if (f.description.isNotBlank())
                            ({ Text(f.description) }) else null,
                        keyboardOptions = if (f.type == "number" || f.type == "integer")
                            KeyboardOptions(keyboardType = KeyboardType.Number)
                        else KeyboardOptions.Default,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            Spacer(Modifier.height(18.dp))
            val complete = elicitationComplete(e.fields, text)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onDecline) { Text(stringResource(R.string.decline)) }
                Spacer(Modifier.width(8.dp))
                Button(enabled = complete, onClick = {
                    onAccept(elicitationValues(e.fields, text, bools))
                }) { Text(stringResource(R.string.submit)) }
            }
        }
    }
}

/** Split the chat's lanes into live work and history, each NEWEST FIRST. The core hands us
 *  transcript order (oldest first); reversing the view before filtering keeps both groups
 *  in the order the user reads them without touching the snapshot we were given. */
internal fun partitionActivity(lanes: List<ActiveWork>): Pair<List<ActiveWork>, List<ActiveWork>> {
    val newestFirst = lanes.asReversed()
    return newestFirst.filter { it.running } to newestFirst.filter { !it.running }
}

/** The chat's WORK lanes: sub-agent runs (a delegate and the child tool calls it made)
 *  and anything still in flight (CONTRACT §3.7). goose keeps sub-agent SESSIONS off
 *  ACP, so this is the only place the phone can show what a delegate is doing while it
 *  runs — the transcript shows the delegate as one chip that barely changes.
 *
 *  The lane list itself, with no chrome: the pane and the empty state both draw it, so
 *  the rows cannot drift between the two. */
@Composable
private fun ActivityLaneList(cm: ConnectionManager, modifier: Modifier = Modifier) {
    val lanes = cm.activity.value
    if (lanes.isEmpty()) {
        Text(
            stringResource(R.string.activity_empty),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.outline,
            modifier = modifier.padding(top = 8.dp),
        )
        return
    }
    val (active, finished) = partitionActivity(lanes)
    LazyColumn(modifier.fillMaxWidth()) {
        // NEWEST FIRST inside each group: lanes come in transcript order, so the live
        // one used to be at the BOTTOM — the top of the pane was always ancient work.
        // Keys carry the group so a lane id can never be ambiguous across the divider.
        items(active, key = { "active-${it.id}" }) { lane ->
            ActivityLaneRow(lane)
        }
        if (finished.isNotEmpty()) {
            item(key = "activity-finished-header") {
                Row(verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(top = 10.dp, bottom = 2.dp)) {
                    HorizontalDivider(Modifier.weight(1f))
                    Text(
                        stringResource(R.string.activity_finished),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.outline,
                        modifier = Modifier.padding(horizontal = 8.dp),
                    )
                    HorizontalDivider(Modifier.weight(1f))
                }
            }
            items(finished, key = { "finished-${it.id}" }) { lane ->
                ActivityLaneRow(lane, dimmed = true)
            }
        }
    }
}

/** One lane row. Finished work stays legible but sits back from what is running now —
 *  the pane answers "what is happening" first, and history is context for that answer. */
@Composable
private fun ActivityLaneRow(lane: ActiveWork, dimmed: Boolean = false) {
    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp).alpha(if (dimmed) 0.65f else 1f)) {
        // `outcome` is the core's answer, NOT the tool call's status. A delegate's
        // call returns its ack ("Delegated to subagent X") a second after it is
        // issued, so `status` reads "completed" for the whole time the subagent
        // works, and this pane said "done" the instant it was fired (reported
        // 2026-11-13). `cancelled` is set when the turn that delegated it was
        // stopped, which kills its subagents with it.
        val running = lane.running
        val badge = when (lane.outcome) {
            "running" -> "running"
            "cancelled" -> "cancelled"
            "failed" -> "failed"
            "unfinished" -> "unfinished"
            else -> "done"
        }
        val tint = when (lane.outcome) {
            "running" -> MaterialTheme.statusColors.connecting
            "failed" -> MaterialTheme.colorScheme.error
            "cancelled" -> MaterialTheme.colorScheme.onSurfaceVariant
            else -> MaterialTheme.statusColors.online
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(
                if (lane.subagent) Icons.Filled.Build else Icons.Filled.Refresh,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(16.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(
                lane.title.ifBlank { "tool call" },
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = if (lane.subagent) FontWeight.SemiBold else FontWeight.Normal,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            Text(badge, style = MaterialTheme.typography.labelSmall, color = tint)
        }
        if (lane.detail.isNotBlank()) {
            Text(
                lane.detail,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 24.dp, top = 2.dp),
            )
        }
        // What it is doing NOW. The child's own tool calls arrive on the
        // delegate row while it works, so this is real progress rather than
        // a spinner: the last step IS its current one.
        if (running) {
            val now = lane.steps.lastOrNull()
            Text(
                if (now != null)
                    "now · ${now.name.replace('_', ' ')} · ${now.detail}"
                else "working…",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.statusColors.connecting,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 24.dp, top = 2.dp),
            )
        }
        // The sub-agent's own tool calls — what it ACTUALLY did, which
        // neither the delegate's chip nor its summary says.
        lane.steps.takeLast(6).forEach { step ->
            Row(Modifier.padding(start = 24.dp, top = 2.dp)) {
                Text(
                    step.name,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.outline,
                )
                Spacer(Modifier.width(6.dp))
                Text(
                    step.detail,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.outline,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (running && lane.steps.size > 6) {
            Text(
                "… ${lane.steps.size - 6} earlier steps",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.outline,
                modifier = Modifier.padding(start = 24.dp, top = 2.dp),
            )
        }
        HorizontalDivider()
    }
}

/** The chat's WORK lanes: sub-agent runs (a delegate and the child tool calls it made)
 *  and anything still in flight (CONTRACT §3.7). goose keeps sub-agent SESSIONS off
 *  ACP, so this is the only place the phone can show what a delegate is doing while it
 *  runs — the transcript shows the delegate as one chip that barely changes.
 *
 *  A sheet rather than a pane: the phone has no room for a second column, so this is
 *  the "in addition to the tools menu" half of the desktop's docked panel. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ActivitySheet(cm: ConnectionManager, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
            Text(stringResource(R.string.background_tasks), style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(8.dp))
            ActivityLaneList(cm)
        }
    }
}

/** The tools-for-this-chat list body, shared by the composer "+" sheet. */
@Composable
private fun ToolManagementBody(cm: ConnectionManager, title: String = "Tools for this chat") {
    Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp).verticalScroll(rememberScrollState())) {
        Text(title, style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(4.dp))
        Text(stringResource(R.string.session_only_note),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.outline)
        Spacer(Modifier.height(12.dp))
        // Rows are the CATALOG of the server this chat lives on, unioned with the chat's own
        // lease. The catalog is what makes an extension the chat LACKS visible and addable —
        // listing only session/extensions/list (what this sheet did) meant a chat whose lease
        // predated an extension could never be told it existed. The session list still wins for
        // a row it has: its DTO is the one remove accepts, and it carries rows since dropped
        // from config (peer rows stay in `detachedPeerExts` so they can be switched back on).
        val attached = cm.sessionExtensionInfos.value
        val catalog = cm.catalogFor(cm.currentSession.value)
        val rows = (attached + catalog.filter { c ->
            attached.none { it.configKey == c.configKey }
        } + cm.detachedPeerExts.value.filter { d ->
            attached.none { it.configKey == d.configKey } &&
                catalog.none { it.configKey == d.configKey }
        }).sortedBy { it.name }
        ConnectionManager.roamPeer(cm.currentSession.value)?.let { peer ->
            Text("This chat lives on $peer — changes apply there.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline)
            Spacer(Modifier.height(12.dp))
        }
        if (rows.isEmpty()) {
            Text(stringResource(R.string.loading), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.outline)
        }
        // sessionExtensionNames holds extension KEYS (see onSessionExtensions).
        val active = cm.sessionExtensionNames.value.toSet()
        rows.forEach { e ->
            val isOn = e.configKey in active
            Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(e.name, style = MaterialTheme.typography.bodyLarge)
                    if (e.description.isNotBlank())
                        Text(e.description, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.outline, maxLines = 2)
                }
                // Every switch is live, bundled or not. This used to be
                // `enabled = !(e.bundled && isOn)`, meant to stop a core extension being stripped
                // -- but 8 of the 12 enabled extensions are bundled, so most of the sheet was
                // permanently greyed and read as broken. goose itself imposes no such rule:
                // session/extensions/remove drops a bundled extension for this session happily,
                // and the next new chat starts from config.yaml again, so the blast radius is one
                // conversation.
                Switch(
                    checked = isOn,
                    onCheckedChange = { on -> cm.toggleSessionExtension(e, on) },
                )
            }
            // The expander is about SUB-TOOLS, not attachment: ToolList renders
            // for detached rows too (its own gate, toolsAttributable, hides rows
            // known to have <2 tools). Expanding a detached row peeks its list
            // without keeping it in the session; ticking one tool attaches the
            // extension restricted to that tool.
            ToolList(cm, e, cm.sessionTools.value[e.configKey].orEmpty().toSet()) {
                cm.setSessionTools(e, it)          // this chat only
            }
            HorizontalDivider()
        }
    }
}

/** The "+" composer sheet (Claude-style): attach squares on top, then the tool-approval
 *  mode, then the tools-for-this-chat list. Replaces the old mode pill + attach button. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComposerSheet(
    cm: ConnectionManager,
    onCamera: () -> Unit,
    onPhotos: () -> Unit,
    onFiles: () -> Unit,
    onDismiss: () -> Unit,
    /// Open the chat's Activity pane (sub-agents + running work). Kept here as well as on
    /// the chat's right-edge tab because the tab only exists once the chat HAS lanes — an
    /// empty chat still gets a way to see that the surface exists (and what "no background
    /// work" means) without hunting for it.
    onActivity: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
            val gooseAvailable = cm.currentGooseSupported
            val attachmentsEnabled = gooseAvailable && cm.features.value && cm.grouseToolsEnabled.value
            // Attach squares, Claude-style: three equal tiles across the top.
            Row(Modifier.fillMaxWidth()) {
                listOf(
                    Triple("Camera", Icons.Filled.PhotoCamera, onCamera),
                    Triple("Photos", Icons.Filled.Image, onPhotos),
                    Triple("Files", Icons.Filled.InsertDriveFile, onFiles),
                ).forEach { (label, icon, action) ->
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(
                            alpha = if (attachmentsEnabled) 1f else 0.45f),
                        // Dismiss BEFORE the action: the tile opens the system
                        // picker/camera, and coming back to a sheet that covers
                        // the input hides the attachment just picked. Done here
                        // (not per call site) so a new tile cannot reintroduce
                        // the leak (grouse#17).
                        modifier = Modifier.weight(1f).padding(end = 8.dp)
                            .clickable(enabled = attachmentsEnabled) {
                                onDismiss()
                                action()
                            },
                    ) {
                        Column(
                            Modifier.fillMaxWidth().padding(vertical = 14.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Icon(icon, contentDescription = label, tint = MaterialTheme.colorScheme.primary)
                            Spacer(Modifier.height(6.dp))
                            Text(label, style = MaterialTheme.typography.labelMedium)
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
            HorizontalDivider()
            Spacer(Modifier.height(12.dp))

            // Tool-approval mode: how much the agent may do without asking, this chat.
            // Compact dropdown, not a stack of blocks — the sheet is about attach +
            // tools; the mode is one knob.
            val modeOpt = cm.config.value.firstOrNull { it.id == "mode" }
            ModeDropdown(modeOpt, cm::setOption)
            Spacer(Modifier.height(8.dp))
            HorizontalDivider()
            Spacer(Modifier.height(8.dp))

            // Tools for this chat (session-scoped toggles + per-extension tool lists).
            if (gooseAvailable) LaunchedEffect(Unit) {
                // The session catalog belongs to this chat's owner. Do not populate it
                // from Main's global extension list while a peer chat is displayed.
                cm.refreshSessionSheet()
                // A peer session's explicit calls race its session/load replay —
                // one fetch can return empty (the SDK's routing settles after
                // the reply). Re-ask shortly; a second empty is presumed real.
                if (cm.roamStatus.values.any { it == "ready" }) {
                    kotlinx.coroutines.delay(1500)
                    cm.refreshSessionSheet()
                }
            }
            // Background tasks sits with Tools because they answer the same question — what is
            // this chat doing, and what may it use. Same mark, same name as the app-bar "…"
            // menu and the header glyph: one feature, one symbol, wherever it is entered.
            val laneCount = cm.activity.value.count { it.running }
            if (gooseAvailable) OutlinedButton(
                onClick = { onDismiss(); onActivity() },
                modifier = Modifier.fillMaxWidth(),
            ) {
                BackgroundTasksGlyph(
                    Modifier.size(17.dp),
                    tint = MaterialTheme.colorScheme.primary,
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    when {
                        laneCount > 0 -> stringResource(R.string.background_tasks) + " — $laneCount running"
                        cm.activity.value.isNotEmpty() ->
                            stringResource(R.string.background_tasks) + " — ${cm.activity.value.size} recent"
                        else -> stringResource(R.string.background_tasks)
                    },
                )
            }
            Spacer(Modifier.height(8.dp))

            if (gooseAvailable) ToolManagementBody(cm, title = "Tools")
            Spacer(Modifier.height(4.dp))
            HorizontalDivider()
            Spacer(Modifier.height(8.dp))
            // Compact conversation — was in the Tune panel; the + sheet is its home now.
            if (gooseAvailable) OutlinedButton(onClick = { cm.compact() }, enabled = !cm.compacting.value,
                modifier = Modifier.fillMaxWidth()) {
                if (cm.compacting.value) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.width(8.dp))
                }
                Text(if (cm.compacting.value) "Compacting…" else "Compact conversation")
            }
        }
    }
}

/** Best-effort guess whether a model can accept images, to warn before hanging a text-only model. */
/** The thread a chat is about, inline: its open loops and its handed-over work.
 *
 *  This is the "special" part of a thread chat — the same rows My Day shows, above the
 *  conversation, so a discussion has the state in front of it. Collapsed by default to a
 *  one-line summary; expanded it lists what is there. It reads the same `on_tasks`
 *  payload the tab does (deterministic, no model turn), refreshed on entry, because
 *  assistant-state has no push. */
@Composable
private fun ThreadPanel(cm: ConnectionManager, label: String) {
    // OPEN by default, and deliberately NOT rememberSaveable: a saved `false` from an
    // earlier visit (or an earlier build, where collapsed was the default) came straight
    // back and the panel read as a chip with a number on it — the exact thing this panel
    // exists to avoid. The area's cards ARE the point of the thread chat.
    var expanded by remember(label) { mutableStateOf(true) }
    LaunchedEffect(label) { cm.refreshTasks() }
    // An issue chat's panel is its one item; an area chat's is every row filed there.
    val issue = label.startsWith(ISSUE_LABEL_PREFIX)
    val items = cm.openTasks.value.filter {
        if (issue) issueLabel(it.id) == label else it.thread == label
    }
    val tasks = if (issue) emptyList() else cm.handedTasks.value.filter { it.thread == label }
    if (items.isEmpty() && tasks.isEmpty()) return
    val summary = listOfNotNull(
        items.size.takeIf { n -> n > 0 }?.let { n -> "$n open" },
        tasks.size.takeIf { n -> n > 0 }?.let { n -> "$n handed over" },
    ).joinToString(" · ")
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)) {
        Row(
            Modifier.fillMaxWidth().clickable { expanded = !expanded }
                .padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                if (issue) items.firstOrNull()?.title.orEmpty() else threadName(label),
                style = MaterialTheme.typography.labelLarge,
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(summary, style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.outline)
            Icon(
                if (expanded) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                contentDescription = if (expanded) "collapse" else "expand",
                tint = MaterialTheme.colorScheme.outline,
                modifier = Modifier.size(18.dp),
            )
        }
        if (expanded) {
            // The SAME cards My Day paints, not a text summary of them: "cards inline" was
            // the request, and a one-line restatement of each row made the panel a list of
            // reminders about the list. Read-only here (no Done/Snooze buttons) — acting on
            // an item belongs in My Day, where the whole board is in front of you.
            tasks.forEach { t ->
                HandedRow(t, modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp))
            }
            items.forEach { it ->
                TaskRow(it, modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp), actions = false)
            }
        }
    }
}

private fun isLikelyVisionModel(model: String): Boolean {
    val s = model.lowercase()
    return listOf(
        "gemini", "claude", "gpt-4o", "gpt-4.1", "gpt-5", "o3", "o4-", "llava", "vision",
        "-vl", "qwen2-vl", "qwen2.5-vl", "qwen3-vl", "pixtral", "minicpm", "internvl",
        "gemma-3", "gemma3", "mmproj", "molmo", "phi-3.5-vision", "phi-4-multimodal", "llama-3.2",
    ).any { s.contains(it) }
}

private fun prettyOption(raw: String) = when (raw) {
    "allow_once" -> "Allow once"
    "allow_always" -> "Always allow"
    "reject_once" -> "Reject"
    "reject_always" -> "Always reject"
    else -> raw.replace('_', ' ').replaceFirstChar { it.uppercase() }
}

// ---- Sessions ---------------------------------------------------------------

/** The live turn-state line under the typing indicator, re-read once a second while a
 *  turn is in flight. Its own composable so the polling loop can be skipped entirely
 *  when Developer diagnostics is off — a `produceState` cannot skip itself. */
@Composable
internal fun turnStateReadout(cm: ConnectionManager): String {
    val diag by produceState("", cm.busy.value) {
        while (true) { value = cm.turnDiag(); delay(1000) }
    }
    return diag
}

/** The core's turn-lifecycle log: prompt sent, run start/end, the reply, and every
 *  finish decision (including the ones that were IGNORED because nothing was in
 *  flight). Long-press the chat title to open it. */
@Composable
internal fun TurnLogDialog(cm: ConnectionManager, onDismiss: () -> Unit) {
    val log = remember { cm.turnLog().ifBlank { "(no turn events yet)" } }
    val clip = LocalClipboardManager.current
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.close)) } },
        // Copy rather than screenshot: a stuck turn needs the whole log pasted
        // somewhere it can be read, not a crop of a scrollable dialog.
        dismissButton = {
            TextButton(onClick = { clip.setText(AnnotatedString(log)) }) { Text("Copy") }
        },
        title = { Text("Turn log") },
        text = {
            Column(Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState())) {
                Text(log, style = MaterialTheme.typography.bodySmall.copy(
                    fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace))
            }
        },
    )
}


/**
 * A file the SERVER shared, as a card in the transcript.
 *
 * The transcript carries a REFERENCE — name, type, size, digest, server path —
 * and never the bytes: a blob in a tool result is stored in the session, re-sent
 * on every replay and shown to the model (measured: a 1 MiB PDF is ~350k tokens
 * of context per turn). So the card is the download. `cm.fileDownloads` is the
 * state, keyed by the server path, which is what the core reports on.
 */
/** Long edge an inline preview is decoded at. Bigger than the box it paints in
 *  (420dp wide, 320dp tall) so it stays sharp on a dense screen; small enough that
 *  a 12 MP photo does not become a 48 MB bitmap. */
private const val INLINE_IMAGE_PREVIEW_PX = 1600

/** The box a reply's picture is fitted into. Wide enough to read a chart, capped so a
 *  portrait photo cannot own the whole screen; the aspect ratio then decides the actual
 *  width, which is what keeps a narrow image left-aligned instead of floating centred
 *  in a full-width frame. */
private val INLINE_IMAGE_MAX_W = 340.dp
private val INLINE_IMAGE_MAX_H = 300.dp

/**
 * Decode a file the core cached, downsampled to at most [maxPx] on its long edge.
 *
 * `inJustDecodeBounds` first, then a power-of-two `inSampleSize`: decoding a full
 * camera JPEG to paint a 420dp box allocates tens of megabytes and is the usual
 * reason an image list janks or dies. Returns null for anything unreadable, so the
 * caller can fall back to the ordinary download card instead of an empty frame.
 */
private fun decodeScaledImage(ctx: Context, path: String, maxPx: Int): Bitmap? {
    if (path.isEmpty()) return null
    // Two shapes reach here: the core's private copy (a file path) and a copy this
    // app already exported to Downloads (a MediaStore content:// URI). Refusing the
    // second one is how an inline image could silently degrade back into a chip, so
    // both are decoded — same sampling either way.
    val stream: () -> java.io.InputStream? = if (path.startsWith("content://")) {
        { runCatching { ctx.contentResolver.openInputStream(android.net.Uri.parse(path)) }.getOrNull() }
    } else {
        if (!java.io.File(path).isFile) return null
        { java.io.File(path).inputStream() }
    }
    return runCatching {
        val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        stream()?.use { android.graphics.BitmapFactory.decodeStream(it, null, bounds) }
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= maxPx) sample *= 2
        stream()?.use {
            android.graphics.BitmapFactory.decodeStream(
                it, null, android.graphics.BitmapFactory.Options().apply { inSampleSize = sample })
        }
    }.getOrNull()
}

@Composable
internal fun SharedFileRow(cm: ConnectionManager, m: ChatMessage, ctx: Context) {
    // A row the core called a share but sent no reference for: paint the caption
    // rather than nothing. An invisible row is indistinguishable from a bug, and
    // that is exactly how a missing card read when this was first tested.
    val file = m.files.firstOrNull() ?: run {
        Text(
            m.text.ifBlank { "shared file" },
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        )
        return
    }
    val state = cm.fileDownload(file)
    val phase = state?.state ?: "idle"
    val busy = phase == "downloading"
    val ready = phase == "saved"
    // An image in the reply is part of the reply, so it is fetched without a tap.
    // Keyed on the path: a replayed row paints its cached copy rather than asking
    // again, and the core answers `saved` from its own cache anyway.
    val inline = isInlineImage(file.mime, file.name, file.bytes)
    LaunchedEffect(file.path) {
        if (inline && cm.fileDownload(file) == null) cm.fetchFile(file)
    }
    // The preview, once the bytes are here. A copy exported to Downloads is a
    // content:// URI and BitmapFactory cannot read it — inline images are NOT
    // exported (ConnectionManager.onFile keeps the private copy for exactly this).
    val localPath = if (inline && ready) state?.localPath.orEmpty() else ""
    val preview = remember(localPath) {
        if (localPath.isEmpty()) null else decodeScaledImage(ctx, localPath, INLINE_IMAGE_PREVIEW_PX)
    }
    var viewerOpen by remember(file.path) { mutableStateOf(false) }
    if (preview != null) {
        // The picture's OWN width, capped — not the column's. `fillMaxWidth` made a
        // narrow image sit centred in a wide frame with empty space either side, which
        // reads as a broken layout rather than as a reply carrying a picture.
        val density = LocalDensity.current
        val ratio = preview.width.coerceAtLeast(1).toFloat() / preview.height.coerceAtLeast(1).toFloat()
        val maxWpx = with(density) { INLINE_IMAGE_MAX_W.toPx() }
        val maxHpx = with(density) { INLINE_IMAGE_MAX_H.toPx() }
        val wPx = if (ratio >= maxWpx / maxHpx) maxWpx else maxHpx * ratio
        val shownW = with(density) { wPx.toDp() }
        val shownH = with(density) { (wPx / ratio).toDp() }
        Image(
            bitmap = preview.asImageBitmap(),
            contentDescription = file.name,
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .padding(vertical = 3.dp)
                .width(shownW)
                .height(shownH)
                .clip(MaterialTheme.shapes.medium)
                // Tap enlarges, which is what the eye expects from a picture in a
                // conversation. The full-screen view carries the only way back out to
                // another app, because an inline image is never exported to Downloads.
                .clickable { viewerOpen = true },
        )
        if (viewerOpen) {
            Dialog(
                onDismissRequest = { viewerOpen = false },
                // Edge to edge: the default dialog width would letterbox it all over
                // again, which is the thing the tap is trying to escape.
                properties = DialogProperties(usePlatformDefaultWidth = false),
            ) {
                Box(
                    Modifier.fillMaxSize().background(Color.Black)
                        .clickable { viewerOpen = false },
                    contentAlignment = Alignment.Center,
                ) {
                    Image(
                        bitmap = preview.asImageBitmap(),
                        contentDescription = file.name,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize().padding(8.dp),
                    )
                    TextButton(
                        onClick = { viewerOpen = false; openLocalFile(ctx, localPath, file.mime) },
                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp),
                    ) { Text("Open") }
                }
            }
        }
        return
    }
    // A row that IS an image but did not paint is a bug, and a chip that just says
    // "saved" makes it look like a design choice. Say which part failed instead: the
    // bytes arrived and the decoder refused them, or a non-store copy is all we have.
    LaunchedEffect(file.path, phase) {
        if (inline) cm.noteApp("file ${file.name}: inline phase=$phase local=${state?.localPath.orEmpty()}")
    }
    val label = when {
        busy && (state?.total ?: 0) > 0 ->
            "downloading ${((state!!.received * 100) / state.total).toInt()}%"
        busy -> "downloading…"
        ready && inline && preview == null ->
            "image · could not decode — tap to open"
        ready -> if (state?.localPath?.startsWith("content://") == true)
            "saved to Downloads · tap to open" else "saved · tap to open"
        phase == "failed" -> state?.message?.takeIf { it.isNotBlank() } ?: "could not fetch"
        else -> attachmentSubtitle(file)
    }
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth().widthIn(max = 420.dp)
            .padding(vertical = 2.dp)
            .clickable {
                if (busy) return@clickable
                if (ready) openLocalFile(ctx, state!!.localPath, file.mime)
                else cm.fetchFile(file)
            }
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 9.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    attachmentIcon(file.mime, file.name),
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(file.name, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium)
                    Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.labelSmall,
                        color = if (phase == "failed") MaterialTheme.colorScheme.error
                                else MaterialTheme.colorScheme.outline)
                }
                Spacer(Modifier.width(8.dp))
                if (busy) CircularProgressIndicator(Modifier.size(15.dp), strokeWidth = 1.6.dp)
                else Icon(
                    if (ready) Icons.AutoMirrored.Filled.OpenInNew else Icons.Filled.Download,
                    contentDescription = if (ready) "open" else "download",
                    modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.primary,
                )
            }
            if (busy && (state?.total ?: 0) > 0) {
                Spacer(Modifier.height(6.dp))
                LinearProgressIndicator(
                    progress = { (state!!.received.toFloat() / state.total.toFloat()).coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth().height(2.dp),
                )
            }
        }
    }
}

/** Hand a downloaded file to whatever app handles its type. */
private fun openLocalFile(ctx: Context, path: String, mime: String) {
    if (path.isEmpty()) return
    runCatching {
        // A share exported to Downloads is already a public content:// URI (see
        // exportToDownloads); the private ones still come through FileProvider.
        val uri = if (path.startsWith("content://")) {
            android.net.Uri.parse(path)
        } else {
            androidx.core.content.FileProvider.getUriForFile(
                ctx, "${ctx.packageName}.fileprovider", java.io.File(path))
        }
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mime.ifBlank { "application/octet-stream" })
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        ctx.startActivity(Intent.createChooser(intent, "Open"))
    }.onFailure {
        Toast.makeText(ctx, "no app can open " + path.substringAfterLast('/'),
            Toast.LENGTH_SHORT).show()
    }
}
