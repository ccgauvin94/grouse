// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/**
 * The app's UI DTOs. Kept as plain records, exactly the shapes the UI reads; the
 * controller translates grouse-core records into these (one mapping layer, per the
 * desktop's pattern). The grouse-core records are enriched (SessionSummary carries
 * projectId/messageCount/model/hasRecipe; ConfigOption carries named choices), so the
 * translation is mechanical.
 */

/** A selectable value inside a [ConfigOption] (goose "select" config) or an
 *  elicitation form's oneOf options; `description` is optional explanatory text. */
data class Choice(val value: String, val label: String, val description: String = "")

/** One goose session config knob. `kind` is the ACP option kind: select, boolean,
 * or unknown when the server did not provide enough information to identify it. */
data class ConfigOption(
    val id: String,
    val name: String,
    val currentValue: String,
    val choices: List<Choice>,
    // Keep this last with a default so existing positional select-option callers stay valid.
    val kind: String = "unknown",
)

/** An image to attach to a prompt (base64 payload + mime). */
data class ImageBlock(val mimeType: String, val dataB64: String)

/**
 * A non-image file attached to a prompt.
 *
 * Holds the SAF URI, never the bytes. goose DROPS a `resource` content block
 * whose contents are a base64 `blob` (no `else` in its prompt converter), so
 * inlining a file is what made "attach a PDF" show a chip and deliver nothing.
 * The core uploads the file to the server instead and the prompt then carries a
 * `resource_link`; extraction happens server-side, so the app never parses it.
 */
data class FileBlock(
    val name: String,
    val mimeType: String,
    val uri: android.net.Uri,
    /** From the provider, for the chip's size; -1 when it will not report one. */
    val bytes: Long = -1,
)

/** One choice in a tool-approval request (allow_once / allow_always / reject_*). */
data class PermOption(val optionId: String, val label: String, val kind: String)

/** A resumable server-side goose session, from session/list. */
data class SessionInfo(
    val sessionId: String,
    val title: String,
    val updatedAt: String,
    val messageCount: Int,
    val model: String,
    /** One-line preview of the last message (server-side, opt-in via includeLastMessageSnippet). */
    val snippet: String = "",
    // Where the session's TOOLS run. No longer what a session belongs to -- see projectId.
    val cwd: String = "",
    /** True when this session was started from a recipe (session/list's `hasRecipe`). */
    val hasRecipe: Boolean = false,
    /** The project this session is filed under, or null for unfiled. */
    val projectId: String? = null,
    /** True while the session has backgrounded (staged) content the UI has
     *  not shown yet — the green-dot indicator. */
    val hasNew: Boolean = false,
    /** True when the session is archived (server stamps `_meta.archivedAt`).
     *  Archived chats stay reachable under the drawer's ARCHIVED section and
     *  can be restored via unarchive. */
    val archived: Boolean = false,
    /** The session's MODE, `chat` or `dev` (the `grouse.mode` tag). Effective, never
     *  blank: the core asks which sessions carry each known value, because a tag is
     *  never returned with a row, and stamps the answer. A mode is fixed at creation —
     *  our goose has no mutation for tags — so this is a readout, not a setting. */
    val mode: String = "chat",
    /** True when this row is a paint-only directory cache, not a fresh server list. */
    val cached: Boolean = false,
) {
    /** A dev session: it carries the mode tag, which is what gates the dev-only UI
     *  (plan mode today). An unknown/absent mode is a plain chat. */
    val isDev: Boolean get() = mode == "dev"
}

/** One assistant-state item — an open loop, a waiting-on, an obligation — as the My
 *  Day tab paints it. Deliberately slim: raw evidence and provenance stay on the
 *  server, so only what a row shows crosses the wire (core `tasks.rs` projects it). */
/** One answerable option on a decision card. */
data class DecisionOption(
    val id: String,
    val label: String,
    val effect: String = "",
)

/** A question with answerable options, carried in an item's `meta.decision`
 *  (assistant-state, 2026-12-05). Null on every ordinary row; My Day draws the
 *  options as buttons instead of the close/snooze trio when it is present. */
data class Decision(
    val id: String,
    val question: String,
    val options: List<DecisionOption>,
    val default: String = "",
    val state: String = "open",
)

data class TaskItem(
    val id: String,
    val kind: String,
    val state: String,
    val title: String,
    val detail: String = "",
    val owner: String = "",
    /** ISO instant, when the server has one (an obligation's deadline). */
    val dueAt: String = "",
    val salience: Double = 0.0,
    /** The one-line outcome for a closed item; empty while it is open. */
    val resolution: String = "",
    /** When a snoozed item comes back (ISO instant). Empty unless state is `snoozed`. */
    val snoozeUntil: String = "",
    /** The area this item belongs to, as the server's normalised label (`chami-billing`);
     *  empty when it has none. A LABEL, not a container: one thread can hold several items
     *  over its life, and nothing in the server keys on it. */
    val thread: String = "",
    /** When the assistant added this to the board (ISO instant, UTC). This is the row's
     *  timeline anchor: `addedLabel` turns it into "added 07:21" / "added Mon". It was
     *  always on the wire — the core simply dropped it, which is why no row had a date. */
    val firstSeen: String = "",
    /** The freshest sighting of this row. A re-raised loop is an old row with new news
     *  attached, so `firstSeen` alone would date it wrongly; shown only when it moved. */
    val lastSeen: String = "",
    /** When it left the board (ISO instant); blank while it is open. */
    val closedAt: String = "",
    /** The question's options, when this row IS a decision; null for every
     *  ordinary loop. */
    val decision: Decision? = null,
    /** A drafted reply, the steps or the options the assistant left on this row
     *  (`Prepared.kt`); null when there is nothing prepared. */
    val prepared: Prepared? = null,
    /** When the user made their move and this row began waiting on someone else (ISO
     *  instant, UTC); blank while the next move is the user's. The row is still open. */
    val waitingSince: String = "",
)

/** Work the assistant handed over — assistant-state's `task` row, not an item.
 *
 *  An item is a fact that needs attention; a task is an act. It has a state
 *  (`running`, or `review` when the work stopped and is waiting for a look), the
 *  session that did it, the line it came back with, and the files it left behind.
 *  Its rows arrive in the same `on_tasks` envelope as the items, under `tasks`. */
data class AgentTask(
    val id: String,
    val title: String,
    val state: String,
    /** The area it belongs to — same nullable label an item carries. */
    val thread: String = "",
    /** The goose session doing the work; blank when the task outlived it. */
    val sessionId: String = "",
    /** What was asked for (the core trims this to 300 characters). */
    val request: String = "",
    /** The line it came back with: empty until it reaches `review`. */
    val result: String = "",
    /** Paths in the agent's own workspace — where the answer was written. */
    val artifacts: List<String> = emptyList(),
    val createdAt: String = "",
    val updatedAt: String = "",
) {
    /** The row's timeline anchor — when the work was handed over. */
    val addedStamp: String get() = createdAt
}

/** One `tasks` row, or null when it has no id (a row without one cannot be keyed
 *  or opened, so it is dropped rather than painted under a made-up key). Pure, so
 *  it is unit-tested the way the other wire parsers are. */
internal fun agentTaskFrom(o: kotlinx.serialization.json.JsonObject): AgentTask? {
    val id = o["id"]?.jsonPrimitive?.contentOrNull ?: return null
    val artifacts = (o["artifacts"] as? kotlinx.serialization.json.JsonArray)?.mapNotNull {
        (it as? kotlinx.serialization.json.JsonObject)?.get("path")?.jsonPrimitive?.contentOrNull
    } ?: emptyList()
    return AgentTask(
        id = id,
        title = o["title"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        state = o["state"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        thread = o["thread"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        sessionId = o["session_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        request = o["request"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        result = o["result"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        artifacts = artifacts,
        createdAt = o["created_at"]?.jsonPrimitive?.contentOrNull.orEmpty(),
        updatedAt = o["updated_at"]?.jsonPrimitive?.contentOrNull.orEmpty(),
    )
}

/** A goose project: a named source with a slug, NOT a directory. */
data class ProjectInfo(
    val id: String,
    val name: String,
    val description: String,
    val path: String = "",
    /** Directory this project's chats work in, from a `root: <path>` line in the project's own
     *  content. The core's ProjectSummary does not carry content, so this is only populated
     *  through the unstable sources/list path. */
    val root: String = "",
    /** The project's instructions — the whole projects/<name>.md body, which goose feeds to
     *  sessions filed under the project. Editable through sources/update (whole replace). */
    val content: String = "",
)

/** One scheduled job from `schedules/list`.
 *
 *  `source` is the recipe file the job runs. When the job was made with `recipes/schedule` that
 *  path is the LIBRARY file, so editing the recipe changes what runs; when it was made with
 *  `schedules/create` the scheduler wrote its own private copy and the library is irrelevant to
 *  it. Same DTO, and the only way to tell them apart is the path. */
data class ScheduleInfo(
    val id: String,
    val cron: String,
    val source: String,
    val paused: Boolean,
    val running: Boolean,
    val lastRun: String? = null,
    val currentSessionId: String? = null,
) {
    /** The recipe-library id this job runs, if it runs one. */
    val recipeFile: String get() = source.substringAfterLast('/')
}

/** A saved recipe, with the whole server DTO kept alongside the fields the UI shows.
 *
 *  KEEPING `raw` IS NOT OPTIONAL. Saving goes back through `recipes/save`, which replaces the
 *  entire recipe -- so an edit rebuilt from only the modelled fields would silently drop
 *  everything this class does not model: extension allowlists, sub-recipe wiring, response
 *  schemas, retry config. The UI edits a copy of `raw` and sends that. */
data class RecipeInfo(
    val id: String,
    val title: String,
    val description: String,
    val cron: String?,
    val provider: String?,
    val model: String?,
    val prompt: String?,
    val instructions: String?,
    val parameters: List<RecipeParam>,
    val subRecipes: List<String>,
    val extensions: List<String>,
    val filePath: String,
    val raw: JsonObject,
)

/** One skill from `sources/list {type: skill}` -- the same API that backs projects. */
data class SkillInfo(
    val name: String,
    val description: String,
    val content: String,
    val path: String,
    val global: Boolean,
    val writable: Boolean,
)

data class RecipeParam(
    val key: String,
    val requirement: String,
    val description: String,
    val default: String?,
)

/** One goose extension from the ACP `config/extensions/list` method (goose ≥1.42). */
data class ExtInfo(
    val name: String,
    val enabled: Boolean,
    val type: String,
    val description: String,
    val configKey: String,   // key in config.yaml
    // Core/required -- never offered for removal by a per-session extension profile (safety guard).
    val bundled: Boolean = false,
    // The verbatim "extension" object as goose LISTED it. That is not the shape the add
    // methods accept -- a listed remote extension is `type: streamable_http`, which add rejects
    // outright -- so it goes through toExtensionDto on the way back in.
    val raw: JsonObject = JsonObject(emptyMap()),
    // True when this object came from a roam PEER's session/extensions/list. Session-scoped
    // tool operations on a federated session must only ever round-trip these: a local
    // catalog DTO of the same name can carry commands/paths that don't exist on the peer,
    // and pushing one would silently rewrite the peer's session extension.
    val fromPeer: Boolean = false,
)

/** Convert an extension as goose REPORTS it into the shape goose ACCEPTS.
 *
 *  These are not the same shape, and nothing says so. `config/extensions/list` and
 *  `session/extensions/list` hand back config.yaml's spelling -- `type: streamable_http` with a
 *  `uri` and a header MAP -- while the add methods take a tagged enum of builtin | platform |
 *  mcp, where a remote server is `{type: mcp, server: {type: http, url, headers: [{name, value}]}}`.
 *
 *  Feeding a listed extension straight back to add fails with -32602 "unknown variant
 *  `streamable_http`". That mattered because editing a tool allowlist is remove-then-add: the
 *  remove succeeded, the add was rejected, and the extension vanished from the session with no
 *  error surfaced anywhere -- which looks exactly like "my tool changes do nothing".
 *
 *  builtin and platform pass through: they are already variants the add method knows. */
internal fun toExtensionDto(raw: JsonObject): JsonObject {
    val type = raw["type"]?.jsonPrimitive?.contentOrNull ?: return raw
    if (type == "builtin" || type == "platform" || type == "mcp") return raw
    val name = raw["name"]?.jsonPrimitive?.contentOrNull ?: return raw

    val server = when (type) {
        "stdio" -> buildJsonObject {
            put("type", "stdio"); put("name", name)
            put("command", raw["cmd"]?.jsonPrimitive?.contentOrNull ?: "")
            put("args", (raw["args"] as? JsonArray) ?: JsonArray(emptyList()))
            // Literal env VALUES when the server exposed them (`envs`). goose usually
            // does not: its list moves them to secret storage and reports only NAMES,
            // as `envKeys` (camelCase on the wire) — see the envKeys copy below.
            put("env", JsonArray((raw["envs"] as? JsonObject).orEmpty().map { (k, v) ->
                buildJsonObject {
                    put("name", k); put("value", v.jsonPrimitive.contentOrNull ?: "")
                }
            }))
        }
        // sse and streamable_http are both HTTP transports to goose's client.
        else -> buildJsonObject {
            put("type", if (type == "sse") "sse" else "http"); put("name", name)
            put("url", raw["uri"]?.jsonPrimitive?.contentOrNull ?: "")
            put("headers", JsonArray(
                (raw["headers"] as? JsonObject).orEmpty().map { (k, v) ->
                    buildJsonObject {
                        put("name", k); put("value", v.jsonPrimitive.contentOrNull ?: "")
                    }
                }))
        }
    }
    return buildJsonObject {
        put("type", "mcp")
        put("server", server)
        raw["timeout"]?.let { put("timeout", it) }
        raw["description"]?.let { put("description", it) }
        // The env/secret key NAMES this server needs. Dropping them is silent and
        // fatal for a stdio server that reads one: re-adding Attachments without
        // ATTACHMENTS_DIR starts it at the no-container default, it dies on
        // `mkdir /workspace/attachments`, and the session comes out with no tools —
        // which is the "toggle errors / this chat has no share tool" report
        // (2026-11-06). The wire name is `envKeys`; accept the snake spelling too.
        (raw["envKeys"] ?: raw["env_keys"])?.let { put("envKeys", it) }
        raw["available_tools"]?.let { put("available_tools", it) }
    }
}

internal val chatMessageSeq = java.util.concurrent.atomic.AtomicLong(0)
/** Stable per-message id so the chat LazyColumn keys on identity, not position. copy() preserves it,
 *  so the streaming message keeps the same id as its text grows → its composition is reused, not rebuilt. */
data class ChatMessage(
    val role: String,
    val text: String,
    /** Advisor rows only (`role == "advisor"`): `blocker`, `concern` or `nit`. Empty on every
     *  other row, and on advisor rows the UI draws it as the small badge that marks the row as
     *  the advisor's and not the assistant's. */
    val advisorSeverity: String = "",
    /** Assistant rows only: the card this message carries (`Item.card`, docs/CARDS.md), as
     *  JSON, or empty. When set, [text] is the message with the card block removed. */
    val card: String = "",
    val images: List<ImageBlock> = emptyList(),
    // Files that rode this prompt, for the bubble's attachment cards. The core's
    // own record (AttachedFile, built from Item.files) is preferred because it
    // survives a reload; the send-time FileBlocks are only a fallback for an
    // older core library that carried a count but no records.
    val files: List<AttachedFile> = emptyList(),
    // Extra detail for a "tool" message: the tool's rawInput (command/args) — Desktop shows this,
    // Grouse was discarding it and only keeping the title. Unused by other roles.
    val detail: String = "",
    // Tool-role only: goose's toolCallId (correlates tool_call_update notifications),
    // lifecycle status (in_progress/completed/failed), and the tool's OUTPUT text when the
    // completion update carried content. Live sessions only — replays don't reconstruct these.
    val toolCallId: String = "",
    val status: String = "",
    val output: String = "",
    val id: Long = chatMessageSeq.getAndIncrement(),
    // Generation stats, stamped onto the assistant message when the turn ends. Held per message
    // rather than as one "latest" value so long-pressing any reply can show its own numbers;
    // replayed history has none, because the server transcript does not carry them.
    val usage: AcpEvent.MessageUsage? = null,
    // MCP-App ("mcpapp" role) only: the server-hosted template that renders this tool's output,
    // and the cache key it was fetched under. `detail` holds the tool input JSON the template
    // consumes. appHtml is empty while the fetch is in flight — the renderer shows a plain tool
    // row until it lands, and forever if it never does.
    val appKey: String = "",
    val appHtml: String = "",
    // Tool-run framing (issue #13): the model's thinking that preceded a run of
    // tool calls, absorbed by the core so the run reads as one meaningful step
    // instead of a bare call count, and the one-line label drawn from it. On a
    // group, only the FIRST call's row carries them (the core anchors the group
    // on its first call and this client re-groups the rows at render time).
    val summary: String = "",
    val stepThought: String = "",
    // The core's step (run) this tool row belongs to — the toolgroup item's id,
    // shared by all its calls. The chat list re-groups rows at render time, and
    // grouping by role alone would merge the core's steps back into one wall.
    val stepId: String = "",
    // A DELEGATE row only: the tool calls its subagent made, forwarded by the
    // server as they happen. goose keeps subagent sessions off ACP, so this is
    // the only view of the child's work — see Item.steps in the core.
    val steps: List<uniffi.grouse_core.SubagentStep> = emptyList(),
    // The core's transcript position. Rows are INSERTED by this, not appended on
    // arrival: an item can be delivered late (a page of older rows drained back
    // in, an echo after the reply it prompted) and appending put a question
    // below its own answer.
    val seq: Int = 0,
)

/** The UI role a rich transcript item renders as (docs/TRANSCRIPT_MODEL.md). A
 *  ToolGroup is the exception: it expands to one `tool` row per call, so the chat
 *  UI can keep grouping consecutive tool rows itself. */
internal fun itemRole(kind: uniffi.grouse_core.ItemKind): String = when (kind) {
    uniffi.grouse_core.ItemKind.USER -> "user"
    uniffi.grouse_core.ItemKind.AGENT -> "assistant"
    uniffi.grouse_core.ItemKind.THOUGHT -> "thought"
    uniffi.grouse_core.ItemKind.ERROR -> "error"
    uniffi.grouse_core.ItemKind.TOOL, uniffi.grouse_core.ItemKind.TOOL_GROUP -> "tool"
    // A file the server shared: its own row, never a tool chip.
    uniffi.grouse_core.ItemKind.FILE -> "file"
    uniffi.grouse_core.ItemKind.CHART -> "chart"
    uniffi.grouse_core.ItemKind.MCP_APP -> "mcpapp"
    // The dev advisor's note: its own row, wearing a severity badge (docs/ADVISOR.md).
    uniffi.grouse_core.ItemKind.ADVISOR -> "advisor"
}

/** UI-facing event records translated from the grouse-core listeners. Only the shapes the
 *  Screens actually consume survive; everything wire-specific lives in the controller now. */
sealed interface AcpEvent {
    /** Context window used/size + cost (the standard ACP usage_update). */
    data class Usage(val used: Int, val size: Int, val cost: Double, val currency: String) : AcpEvent

    /** Per-message generation stats (tok/s + cost) for one finished assistant reply. */
    data class MessageUsage(
        val outputTokens: Int, val elapsedMs: Long, val ttftMs: Long, val cost: Double?,
    ) : AcpEvent

    /** A pending tool-approval request (session/request_permission). */
    data class Permission(
        val toolCallId: String, val title: String, val detail: String, val options: List<PermOption>,
    ) : AcpEvent

    /** One field of a form elicitation. `type` is string/number/integer/boolean; a non-empty
     *  `options` list means single-select (rendered as choices instead of free text). */
    data class ElicitField(
        val name: String, val type: String, val title: String, val description: String,
        val options: List<Choice>, val required: Boolean,
    )

    /** A tool/extension is requesting structured input (MCP elicitation, ACP form mode, or a
     *  recipe's parameter request). Answer with [ConnectionManager.answerElicitation]:
     *  accept with values, decline, or cancel. `recipeParams` routes the answer to
     *  respond_recipe_params (submit/cancel) instead of respond_elicitation (accept/decline). */
    data class Elicitation(
        val requestKey: String, val message: String, val title: String,
        val fields: List<ElicitField>,
        val recipeParams: Boolean = false,
        /** True for the portable Core elicitation API; unstable Goose forms use the legacy path. */
        val portable: Boolean = false,
    ) : AcpEvent
}

/** One entry of goose's provider inventory (`_goose/unstable/providers/list`).
 *
 *  `configured` is the server's own judgement of whether it has enough config to USE the
 *  provider, and `models` is that provider's inventory — both were previously guessed by
 *  the app from hardcoded lists. `configured` is broader than "the user set this up": it
 *  also covers local endpoints and detected CLIs that need nothing configured, so the
 *  picker also requires [hasCredentials] (a provider config field is actually set). It
 *  defaults true so an older core that doesn't send it behaves as before. */
data class ProviderInfo(
    val id: String,
    val name: String,
    val configured: Boolean,
    val hasCredentials: Boolean = true,
    val models: List<String>,
)

/** What fills the context window if the chat were prompted right now — the server's own
 *  attribution (`_goose/unstable/context/report`, goose ≥1.58), not the provider-billed
 *  last-request totals the donut shows. The two measure different requests, so they will
 *  not agree (goose measured ~7k apart on a 165k conversation); the UI has to say so.
 *
 *  [total] is goose's local tokenizer's count and equals the sum of the top-level
 *  segments. [parts] is the per-extension / per-message slicing of one segment, and adds
 *  up to that segment EXCEPT where a prose section's headings are carried by the segment
 *  alone. */
data class ContextReport(
    val model: String,
    val limit: Long,
    val total: Long,
    val segments: List<ContextSegment>,
    val autoCompactionPending: Boolean,
) {
    companion object {
        fun parse(json: String): ContextReport? {
            val root = try { Json.parseToJsonElement(json) as? JsonObject } catch (e: Exception) { null }
                ?: return null
            val model = (root["model"] as? JsonObject)
            return ContextReport(
                model = model?.get("modelName")?.jsonPrimitive?.contentOrNull ?: "",
                limit = model?.get("contextLimit")?.jsonPrimitive?.contentOrNull?.toLongOrNull() ?: 0L,
                total = root["totalTokens"]?.jsonPrimitive?.contentOrNull?.toLongOrNull() ?: 0L,
                segments = (root["segments"] as? JsonArray)?.mapNotNull { segment(it as? JsonObject) }
                    ?: emptyList(),
                autoCompactionPending = root["autoCompactionPending"]?.jsonPrimitive?.contentOrNull
                    ?.toBooleanStrictOrNull() ?: false,
            )
        }

        private fun segment(obj: JsonObject?): ContextSegment? {
            obj ?: return null
            val tokens = obj["tokenCount"]?.jsonPrimitive?.contentOrNull?.toLongOrNull() ?: 0L
            return ContextSegment(
                category = obj["category"]?.jsonPrimitive?.contentOrNull ?: "",
                label = obj["label"]?.jsonPrimitive?.contentOrNull ?: "",
                tokens = tokens,
                preview = obj["contentPreview"]?.jsonPrimitive?.contentOrNull,
                parts = (obj["parts"] as? JsonArray)?.mapNotNull { segment(it as? JsonObject) }
                    ?: emptyList(),
            )
        }
    }
}

/** One row of [ContextReport]. [category] is goose's own vocabulary:
 *  `system_prompt`, `extension_instructions`, `additional_instructions`, `turn_context`,
 *  `tool_definitions`, `compaction_summary`, `messages`. */
data class ContextSegment(
    val category: String,
    val label: String,
    val tokens: Long,
    val preview: String?,
    val parts: List<ContextSegment>,
)

/** One display row of a [ContextReport]: a goose CATEGORY with its total and the individual
 *  segments that make it up.
 *
 *  Grouping is not cosmetic. `category` is the CLASS (`tool_definitions`, `additional_
 *  instructions`, …) and `label` is the THING (a tool name, a hint file, an extension), so a
 *  flat list prints the class over and over — 40 rows reading "Hints and project
 *  instructions" while the informative string sits in the field nobody shows. [children] is
 *  in the order goose emitted (request order), and the group total is their sum. */
data class ContextGroup(
    val category: String,
    val tokens: Long,
    val children: List<ContextSegment>,
)

/** Category totals, in request order of first appearance — NOT sorted by size. The system
 *  prompt is first because it IS first, and a size-sorted list hides exactly the thing worth
 *  knowing: what the model reads before it reads anything else. */
fun ContextReport.groups(): List<ContextGroup> {
    val order = segments.map { it.category }.distinct()
    return order.map { cat ->
        val inCategory = segments.filter { it.category == cat }
        ContextGroup(cat, inCategory.sumOf { it.tokens }, inCategory)
    }
}

/** How many tokens the provider billed that goose's estimate does not count: the donut's
 *  `used` (the provider's last request) minus the estimate for the next one, when the
 *  provider billed more — `0` when there is no reading or the estimate is the larger one.
 *
 *  goose's estimate counts visible text, tool requests and tool results with its own
 *  tokenizer; a provider that replays the assistant's thinking with every request
 *  (`preserves_thinking`, our opencode-go models) counts that text too. Measured across
 *  five long chats the gap tracked the replayed thinking's size (~3.3 chars/token) almost
 *  exactly — ~200k of a 613k request on a 24k-message chat (gh#143). */
internal fun contextBilledGap(billedUsed: Int?, reportTotal: Long): Int {
    val billed = billedUsed ?: return 0
    if (billed <= 0) return 0
    val gap = billed - reportTotal
    return if (gap > 0) gap.toInt() else 0
}


/** The label prefix of an ISSUE chat in the thread map (core `tasks::issue_label`). */
internal const val ISSUE_LABEL_PREFIX = "issue-"

/** One board item's issue-chat label, spelled exactly as the core and the server spell it:
 *  lowercase, every run of other characters one `-`. Pure, so it is unit-tested against
 *  the core's own examples. */
internal fun issueLabel(itemId: String): String =
    (ISSUE_LABEL_PREFIX + Regex("[^a-z0-9]+").replace(itemId.trim().lowercase(), "-")).trimEnd('-')
