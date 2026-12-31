// SPDX-License-Identifier: AGPL-3.0-or-later

//! Wire payload → core record translation (one implementation, both transports).
//!
//! Tool calls, chunks, session summaries and permission prompts are decoded
//! here so a protocol change cannot land on one wire and be forgotten on the other.

use super::*;

// ---------------------------------------------------------------------------
// Wire → record translation (one implementation, both transports)
// ---------------------------------------------------------------------------

/// Canonical text rendering for a content block. Text passes through;
/// non-text blocks become bracketed markers.
pub(crate) fn content_block_text(
    block: &agent_client_protocol::schema::v1::ContentBlock,
) -> String {
    use agent_client_protocol::schema::v1::ContentBlock;
    match block {
        ContentBlock::Text(text) => text.text.clone(),
        ContentBlock::ResourceLink(_) | ContentBlock::Resource(_) => "[resource]".to_string(),
        ContentBlock::Image(_) => "[image]".to_string(),
        ContentBlock::Audio(_) => "[audio]".to_string(),
        _ => "[unknown]".to_string(),
    }
}

/// When goose says this message was created — epoch seconds, `_meta.goose.created`.
///
/// Every message chunk carries it (`crates/goose/src/acp/server/message_meta.rs`), and it
/// is the ONLY clock a transcript row has: `Item::seq` orders rows inside one chat and
/// nothing else. An area timeline has to interleave chat with events that live outside the
/// transcript (a My Day card, an action taken in another app), and this stamp is what makes
/// that possible. 0 when the server sent none, which a renderer must read as "unknown",
/// never as 1970.
pub(crate) fn chunk_created_for_endpoint(
    chunk: &agent_client_protocol::schema::v1::ContentChunk,
    goose: bool,
) -> i64 {
    if !goose {
        return 0;
    }
    chunk
        .meta
        .as_ref()
        .and_then(|meta| meta.get("goose"))
        .and_then(|goose| goose.get("created"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0)
}

pub(crate) fn chunk_text(chunk: &agent_client_protocol::schema::v1::ContentChunk) -> String {
    content_block_text(&chunk.content)
}

/// The chunk's image payload as a renderable data URI, if it IS an image.
/// The base64 body rides the chunk, so these can be item pixels verbatim.
pub(crate) fn content_image_uri(
    block: &agent_client_protocol::schema::v1::ContentBlock,
) -> Option<String> {
    use agent_client_protocol::schema::v1::ContentBlock;
    if let ContentBlock::Image(image) = block {
        Some(format!("data:{};base64,{}", image.mime_type, image.data))
    } else {
        None
    }
}

/// The shared file a tool call announces, if it announces one.
///
/// `_meta.goose.toolCall.toolName` is the tool's own `<extension>__<tool>` name,
/// sent verbatim by the server, and `rawInput` is the call's arguments — neither
/// is model prose, so both are safe to key a card on.
pub(super) fn share_from_tool_call_for_endpoint(
    tc: &agent_client_protocol::schema::v1::ToolCall,
    goose: bool,
) -> Option<crate::attachments::SharedFile> {
    if !goose {
        return None;
    }
    let tool_name = tc
        .meta
        .as_ref()?
        .get("goose")?
        .pointer("/toolCall/toolName")?
        .as_str()?;
    let raw_input = tc.raw_input.clone().unwrap_or(serde_json::Value::Null);
    crate::attachments::share_from_call(tool_name, &raw_input)
}

/// Map a wire `ToolCall` to the contract's `ToolCallKind` plus the tool's
/// command detail.
#[cfg(test)]
pub(crate) fn tool_call_kind(tc: &ToolCall) -> (ToolCallKind, String) {
    tool_call_kind_for_endpoint(tc, true)
}

pub(crate) fn tool_call_kind_for_endpoint(tc: &ToolCall, goose: bool) -> (ToolCallKind, String) {
    let raw_input = tc.raw_input.clone().unwrap_or(Value::Null);
    let detail = summarize_tool_args(Some(&raw_input));
    if !goose {
        return (ToolCallKind::Plain, detail);
    }
    // The lane panel shows the tool's generic title, so the brief has to ride on
    // the CALL: a delegate's own output does not arrive until the child finishes.
    let goose = tc
        .meta
        .as_ref()
        .and_then(|meta| meta.get("goose"))
        .cloned()
        .unwrap_or(Value::Null);

    // MCP-App path: the server names a UI resource for this tool's output.
    // Until the template is fetched it is still a plain chip.
    let mcp_app = goose.get("mcpApp").cloned().unwrap_or(Value::Null);
    let app_uri = mcp_app
        .get("resourceUri")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let app_ext = mcp_app
        .get("extensionName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let kind = if !app_uri.is_empty() && !app_ext.is_empty() {
        ToolCallKind::McpApp {
            app_key: format!("{app_ext}|{app_uri}"),
            uri: app_uri,
            extension: app_ext,
            input: compact_json(&raw_input),
        }
    } else {
        // Legacy chart fallback (the call carries no mcpApp meta — either an older
        // server, or the initial call before the tool result names its ui://).
        let tool_name = goose
            .pointer("/toolCall/toolName")
            .and_then(Value::as_str)
            .unwrap_or("");
        match (tool_name, chart_spec(&raw_input)) {
            ("autovisualiser__show_chart", Some(spec)) => ToolCallKind::Chart { spec },
            _ => ToolCallKind::Plain,
        }
    };
    (kind, detail)
}

/// Normalise an `autovisualiser__show_chart` call into the ONE chart spec both
/// clients render, or `None` when the call is not a well-formed chart.
///
/// goose's chart tool takes `data: ChartData` — a FLAT object:
/// `{ type, datasets: [{ label, data, … }], labels?, title?, subtitle?,
/// xAxisLabel?, yAxisLabel? }`. A Chart.js config (`{ type, data: { labels,
/// datasets } }`, with `options.title.text`) is also accepted and flattened to
/// the same shape, and a JSON-encoded string `data` is parsed.
///
/// A call the TOOL REJECTED must not become a chart card: the model sometimes
/// puts a stray top-level `data` beside a malformed payload (measured
/// 2026-12-24 on DualSparks.com: `{type, datasets, data: [{x,y}]}` and
/// `{type, datasets, data: {models:[1,2]}}` both failed the server's schema,
/// yet the old fallback took the stray `data` as the spec and drew an empty
/// chart). Validate first — `type` must be a known chart type and `datasets`
/// a non-empty array of datasets with a `data` array — else `None`, and the
/// row stays a plain tool call so the server's error text is what shows.
pub(crate) fn chart_spec(raw_input: &Value) -> Option<String> {
    fn json_or_string(v: &Value) -> Option<Value> {
        match v {
            Value::String(text) => serde_json::from_str::<Value>(text).ok(),
            other if other.is_object() => Some(other.clone()),
            _ => None,
        }
    }
    let data = json_or_string(raw_input.get("data")?)?;
    let obj = data.as_object()?;
    // A Chart.js-style config nests labels/datasets under `data`; goose's flat
    // ChartData keeps them beside `type`.
    let inner = obj.get("data").and_then(Value::as_object);
    let pick = |key: &str| inner.and_then(|m| m.get(key)).or_else(|| obj.get(key));
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| inner.and_then(|m| m.get("type")).and_then(Value::as_str))?;
    if !matches!(kind, "line" | "scatter" | "bar" | "pie" | "doughnut" | "radar") {
        return None;
    }
    let datasets = pick("datasets")?.as_array()?.clone();
    if datasets.is_empty() {
        return None;
    }
    let shaped = datasets.iter().all(|set| {
        set.as_object()
            .is_some_and(|o| o.get("data").is_some_and(Value::is_array))
    });
    if !shaped {
        return None;
    }
    let mut out = serde_json::Map::new();
    out.insert("type".to_string(), Value::String(kind.to_string()));
    out.insert("datasets".to_string(), Value::Array(datasets));
    if let Some(labels) = pick("labels").filter(|l| l.is_array()) {
        out.insert("labels".to_string(), labels.clone());
    }
    for key in ["title", "subtitle", "xAxisLabel", "yAxisLabel"] {
        if let Some(value) = obj.get(key).filter(|v| v.is_string()) {
            out.insert(key.to_string(), value.clone());
        }
    }
    if !out.contains_key("title") {
        if let Some(text) = data
            .pointer("/options/plugins/title/text")
            .filter(|v| v.is_string())
        {
            out.insert("title".to_string(), text.clone());
        } else if let Some(text) = data.pointer("/options/title/text").filter(|v| v.is_string()) {
            out.insert("title".to_string(), text.clone());
        }
    }
    Some(Value::Object(out).to_string())
}

/// The MCP-App identity a `tool_call_update` hydrates, if any. goose only
/// knows a completed call produced an app once the extension's `ui://`
/// resource resolved, so this is read from the UPDATE, not the call.
pub(crate) fn tool_call_app_for_endpoint(
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
    goose: bool,
) -> Option<(String, String)> {
    if !goose {
        return None;
    }
    let app = update.meta.as_ref()?.get("goose")?.get("mcpApp")?;
    let uri = app.get("resourceUri")?.as_str()?;
    let extension = app.get("extensionName")?.as_str()?;
    (!uri.is_empty() && !extension.is_empty()).then(|| (uri.to_string(), extension.to_string()))
}

/// The goose TOOL NAME behind a tool call (`_meta.goose.toolCall.toolName`), e.g.
/// `developer__shell` or `delegate`.
///
/// The display title is the MODEL's prose ("checking the ssh banner and reverse dns"),
/// so this is the only honest identity a call carries. `Core::activity` needs it to tell
/// a deliberate background spawn from a step of the turn itself.
pub(crate) fn tool_call_name_for_endpoint(
    tool: &agent_client_protocol::schema::v1::ToolCall,
    goose: bool,
) -> String {
    if !goose {
        return String::new();
    }
    tool.meta
        .as_ref()
        .and_then(|meta| meta.get("goose"))
        .and_then(|goose| goose.get("toolCall"))
        .and_then(|call| call.get("toolName"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The live-output chunk on a `tool_call_update` (`_meta.toolNotification`
/// with `type: live_output`).
pub(crate) fn tool_live_output_for_endpoint(
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
    goose: bool,
) -> Option<String> {
    if !goose {
        return None;
    }
    let notif = update.meta.as_ref()?.get("toolNotification")?.as_object()?;
    if notif.get("type").and_then(Value::as_str) != Some("live_output") {
        return None;
    }
    let mut chunk = String::new();
    for part in notif.get("params")?.get("chunks")?.as_array()? {
        if let Some(text) = part
            .get("output")
            .and_then(|o| o.get("text"))
            .and_then(Value::as_str)
        {
            chunk.push_str(text);
        }
    }
    Some(chunk)
}

/// The child tool call a SUBAGENT just made, if this update carries one.
///
/// goose keeps subagent sessions out of ACP (`ACP_VISIBLE_SESSION_TYPES`), so the
/// only view of the child's work is what it forwards onto the parent's delegate
/// row: `_meta.toolNotification` with `type: message`, a `subagent:<id>` logger,
/// and `data.type == "subagent_tool_request"` holding the child's tool name and
/// arguments.
#[cfg(test)]
pub(crate) fn tool_subagent_step(
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
) -> Option<crate::SubagentStep> {
    tool_subagent_step_for_endpoint(update, true)
}

pub(crate) fn tool_subagent_step_for_endpoint(
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
    goose: bool,
) -> Option<crate::SubagentStep> {
    if !goose {
        return None;
    }
    let notif = update.meta.as_ref()?.get("toolNotification")?.as_object()?;
    if notif.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    let params = notif.get("params")?.as_object()?;
    let logger = params.get("logger").and_then(Value::as_str)?;
    if !logger.starts_with("subagent:") {
        return None;
    }
    let data = params.get("data")?.as_object()?;
    if data.get("type").and_then(Value::as_str) != Some("subagent_tool_request") {
        return None;
    }
    let call = data.get("tool_call")?.as_object()?;
    let name = call
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(crate::SubagentStep {
        name,
        detail: summarize_tool_args(call.get("arguments")),
    })
}

/// Detail keys in display priority. `command` stays first: for a shell-like tool
/// the command IS the work. The delegate brief fields come next, because the
/// lane panel only has the model's generic "Delegating" title until the child
/// reports its first step. Server bookkeeping (`source`, `subagent`, ...) is
/// deliberately absent — none of it says what the agent was asked to do.
const DETAIL_KEYS: &[&str] = &[
    "command",
    "instructions",
    "task",
    "description",
    "prompt",
    "brief",
    "objective",
    "goal",
    "question",
    "message",
    "path",
    "file_path",
    "query",
    "url",
    "title",
    "name",
];

/// One line of a tool call's arguments, for a status list where the full JSON
/// would be unreadable: the first useful scalar, else a compact rendering of
/// the KNOWN keys only, truncated. Rendering unknown fields would spill large
/// arguments and private values into a one-line label shared with the UI.
fn summarize_tool_args(args: Option<&Value>) -> String {
    const MAX: usize = 120;
    let Some(args) = args.and_then(Value::as_object) else {
        return String::new();
    };
    for key in DETAIL_KEYS {
        if let Some(value) = args.get(*key).and_then(Value::as_str) {
            if !value.trim().is_empty() {
                return truncate_line(value, MAX);
            }
        }
    }
    let known: Map<String, Value> = DETAIL_KEYS
        .iter()
        .filter_map(|key| args.get(*key).map(|value| ((*key).to_string(), value.clone())))
        .collect();
    if known.is_empty() {
        return String::new();
    }
    truncate_line(&Value::Object(known).to_string(), MAX)
}

/// Flatten a value to ONE display line (delegate briefs are often markdown with
/// newlines and bullets), bounded so a long brief cannot stretch a status lane.
fn truncate_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The final text content of a completed `tool_call_update`.
pub(crate) fn tool_final_output(
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
) -> String {
    use agent_client_protocol::schema::v1::{ContentBlock, ToolCallContent};
    let mut outputs = Vec::new();
    for entry in update.fields.content.clone().unwrap_or_default() {
        if let ToolCallContent::Content(content) = entry {
            if let ContentBlock::Text(text) = &content.content {
                outputs.push(text.text.clone());
            }
        }
    }
    outputs.join("\n")
}

pub(crate) fn tool_call_status_str(status: &ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pending",
        ToolCallStatus::InProgress => "in_progress",
        ToolCallStatus::Completed => "completed",
        ToolCallStatus::Failed => "failed",
        _ => "",
    }
}

pub(crate) fn permission_option_kind_str(kind: &PermissionOptionKind) -> &'static str {
    match kind {
        PermissionOptionKind::AllowOnce => "allow_once",
        PermissionOptionKind::AllowAlways => "allow_always",
        PermissionOptionKind::RejectOnce => "reject_once",
        PermissionOptionKind::RejectAlways => "reject_always",
        _ => "",
    }
}

pub(crate) fn config_option_value(
    option: &agent_client_protocol::schema::v1::SessionConfigOption,
) -> String {
    use agent_client_protocol::schema::v1::SessionConfigKind;
    match &option.kind {
        SessionConfigKind::Select(select) => select.current_value.to_string(),
        SessionConfigKind::Boolean(boolean) => boolean.current_value.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn config_option_kind(
    option: &agent_client_protocol::schema::v1::SessionConfigOption,
) -> String {
    use agent_client_protocol::schema::v1::SessionConfigKind;
    match &option.kind {
        SessionConfigKind::Select(_) => "select".to_string(),
        SessionConfigKind::Boolean(_) => "boolean".to_string(),
        _ => "unknown".to_string(),
    }
}

/// Translate the SDK's typed option without discarding its kind or choices.
pub(crate) fn config_option_from_typed(
    option: &agent_client_protocol::schema::v1::SessionConfigOption,
) -> ConfigOption {
    use agent_client_protocol::schema::v1::{SessionConfigKind, SessionConfigSelectOptions};
    let choices = match &option.kind {
        SessionConfigKind::Select(select) => match &select.options {
            SessionConfigSelectOptions::Ungrouped(options) => options
                .iter()
                .map(|choice| ConfigChoice {
                    value: choice.value.to_string(),
                    name: choice.name.clone(),
                })
                .collect(),
            SessionConfigSelectOptions::Grouped(groups) => groups
                .iter()
                .flat_map(|group| group.options.iter())
                .map(|choice| ConfigChoice {
                    value: choice.value.to_string(),
                    name: choice.name.clone(),
                })
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    ConfigOption {
        id: option.id.to_string(),
        value: config_option_value(option),
        name: option.name.clone(),
        kind: config_option_kind(option),
        choices,
    }
}

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn scalar_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Parse one raw ACP option. Legacy goose replies omit `type` and put select
/// choices in `options`; typed ACP replies include the `type` discriminator.
fn parse_config_option(option: &Value) -> Option<ConfigOption> {
    let obj = option.as_object()?;
    let id = obj.get("id")?.as_str()?.to_string();
    let current = obj.get("currentValue");
    let value = scalar_string(current);
    let kind = match obj.get("type").and_then(Value::as_str) {
        Some("boolean") => "boolean",
        Some("select") => "select",
        Some(_) => "unknown",
        None if obj.contains_key("options") || obj.contains_key("choices") => "select",
        // A JSON boolean is explicit value evidence, unlike an empty choices
        // array, which says nothing about the option's kind.
        None if matches!(current, Some(Value::Bool(_))) => "boolean",
        None => "unknown",
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let choices = obj
        .get("options")
        .or_else(|| obj.get("choices"))
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| {
                    let choice = choice.as_object()?;
                    let value = choice.get("value")?;
                    if !matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_)) {
                        return None;
                    }
                    Some(ConfigChoice {
                        value: scalar_string(Some(value)),
                        name: choice
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ConfigOption {
        id,
        value,
        name,
        kind: kind.to_string(),
        choices,
    })
}

/// Parse a reply's `configOptions`. Selectable values arrive under `options`
/// (never `choices` in the current goose reply); preserving them across partial
/// updates is the caller's merge job.
pub(crate) fn parse_config_options_present(result: &Value) -> Option<Vec<ConfigOption>> {
    result
        .get("configOptions")
        .and_then(Value::as_array)
        .map(|options| options.iter().filter_map(parse_config_option).collect())
}

pub(crate) fn parse_config_options(result: &Value) -> Vec<ConfigOption> {
    parse_config_options_present(result).unwrap_or_default()
}

/// The goose project that holds the assistant's OWN conversations — one chat per
/// thread label, opened from My Day's thread groups.
///
/// It is a real project, which is the point: goose injects a filed session's project
/// instructions into its prompts (`agents/state_machine/ops_project.rs`), so the
/// persona the assistant answers with in a thread chat is the project's content, not
/// something a client has to paste in. It is also why the sessions filed under it are
/// NOT chats in the user's list: they are the assistant's working memory for an area,
/// reached from My Day, and both clients hide them by this one rule. That rule lives
/// here rather than in either UI because "shared behaviour lands in the core, once".
pub const ASSISTANT_PROJECT: &str = "assistant";

/// Whether a summary belongs to the assistant's own project.
pub(crate) fn in_assistant_project(summary: &SessionSummary) -> bool {
    summary
        .project_id
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case(ASSISTANT_PROJECT))
}

/// The fields every session summary shares. `lastMessageAt` takes precedence
/// over `updatedAt`: goose bumps `updatedAt` on every load (merely selecting a
/// chat), so ordering/freshness must follow message activity only.
/// Translate one session row using only the negotiated protocol vocabulary.
/// ACP `_meta` is extension space, not permission to interpret another
/// server's Goose keys as standard session fields.
pub(crate) fn summary_from_fields_for_endpoint(
    id: String,
    title: Option<&str>,
    updated_at: Option<&str>,
    cwd: &str,
    meta: Option<&Map<String, Value>>,
    goose: bool,
) -> Option<SessionSummary> {
    let title = title.unwrap_or("");
    if title.is_empty() && id.is_empty() {
        return None;
    }
    if goose && title.starts_with("Scheduled job:") {
        return None;
    }
    let meta = goose.then_some(meta).flatten();
    let snippet = meta
        .and_then(|m| m.get("lastMessageSnippet"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let project_id = project_from_meta(meta);
    let message_count = meta
        .and_then(|m| m.get("messageCount"))
        .and_then(Value::as_i64)
        .unwrap_or(if goose { 0 } else { -1 });
    let model = meta
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let has_recipe = meta
        .and_then(|m| m.get("hasRecipe"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let archived = meta.map(|m| m.contains_key("archivedAt")).unwrap_or(false);
    let last_message = meta
        .and_then(|m| m.get("lastMessageAt"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let updated = if goose && !last_message.is_empty() {
        last_message.to_string()
    } else {
        updated_at.unwrap_or("").to_string()
    };
    let _ = cwd; // carried by the caller's own side table
    let display_title = if title.is_empty() {
        id.clone()
    } else {
        title.to_string()
    };
    Some(SessionSummary {
        id,
        title: display_title,
        updated_at: updated,
        last_message_snippet: snippet,
        project_id,
        message_count,
        model,
        has_recipe,
        has_new: false,
        archived,
        cached: false,
        // Older Goose rows omit tags; newer rows may carry the mode directly.
        // Filtered walks remain the fallback when the row does not.
        mode: crate::session::mode_from_meta(meta, goose),
    })
}

/// Parse a `session/list` reply into summaries plus the side tables the core
/// keeps: cwd for resume resolution and updatedAt for cache freshness.
#[cfg(test)]
pub(crate) fn parse_sessions(
    result: &Value,
) -> (
    Vec<SessionSummary>,
    Vec<(String, String)>,
    Vec<(String, String)>,
) {
    parse_sessions_for_endpoint(result, true)
}

/// Parse a session list with the endpoint's negotiated vocabulary. The
/// wrapper above remains for Goose-only callers and tests; production wire
/// paths use this endpoint-aware form.
pub(crate) fn parse_sessions_for_endpoint(
    result: &Value,
    goose: bool,
) -> (
    Vec<SessionSummary>,
    Vec<(String, String)>,
    Vec<(String, String)>,
) {
    let mut sessions = Vec::new();
    let mut cwds = Vec::new();
    let mut updated_at = Vec::new();
    let Some(list) = result.get("sessions").and_then(Value::as_array) else {
        return (sessions, cwds, updated_at);
    };
    for entry in list {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(session_id) = obj.get("sessionId").and_then(Value::as_str) else {
            continue;
        };
        let cwd = obj.get("cwd").and_then(Value::as_str).unwrap_or("");
        let meta = obj.get("_meta").and_then(Value::as_object);
        let Some(summary) = summary_from_fields_for_endpoint(
            session_id.to_string(),
            obj.get("title").and_then(Value::as_str),
            obj.get("updatedAt").and_then(Value::as_str),
            cwd,
            meta,
            goose,
        ) else {
            continue;
        };
        if !cwd.is_empty() {
            cwds.push((session_id.to_string(), cwd.to_string()));
        }
        if !summary.updated_at.is_empty() {
            updated_at.push((session_id.to_string(), summary.updated_at.clone()));
        }
        // Hidden from every chat list, but its cwd is recorded above on purpose: a
        // thread chat is opened BY ID from My Day, and `session/load` rewrites the
        // working dir from whatever cwd we send. Dropping the side-table entry would
        // quietly move the chat's cwd on the first resume.
        if goose && in_assistant_project(&summary) {
            continue;
        }
        sessions.push(summary);
    }
    (sessions, cwds, updated_at)
}

/// One typed `session/list` entry → summary (the peer's typed reply path).
#[cfg(test)]
pub(crate) fn summary_from_info(label: Option<&str>, info: &SessionInfo) -> Option<SessionSummary> {
    summary_from_info_for_endpoint(label, info, true)
}

pub(crate) fn summary_from_info_for_endpoint(
    label: Option<&str>,
    info: &SessionInfo,
    goose: bool,
) -> Option<SessionSummary> {
    let wire = info.session_id.to_string();
    let summary = summary_from_fields_for_endpoint(
        display_id(label, &wire),
        info.title.as_deref(),
        info.updated_at.as_deref(),
        &info.cwd.to_string_lossy(),
        info.meta.as_ref(),
        goose,
    )?;
    if goose && in_assistant_project(&summary) {
        return None;
    }
    Some(summary)
}

/// The cwd a typed `session/list` entry carries.
pub(crate) fn info_cwd(info: &SessionInfo) -> String {
    info.cwd.to_string_lossy().to_string()
}

// ---------------------------------------------------------------------------
// Permission requests
// ---------------------------------------------------------------------------

/// The flat permission prompt for a wire request.
pub(crate) fn permission_request(req: &RequestPermissionRequest) -> PermissionRequest {
    PermissionRequest {
        session_id: String::new(), // stamped by the wire host via on_chat()
        owner: String::new(),
        tool_call_id: req.tool_call.tool_call_id.to_string(),
        title: req.tool_call.fields.title.clone().unwrap_or_default(),
        detail: req
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .and_then(|raw| raw.get("command"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        options: req
            .options
            .iter()
            .map(|option| crate::PermissionOption {
                option_id: option.option_id.to_string(),
                name: option.name.clone(),
                kind: permission_option_kind_str(&option.kind).to_string(),
            })
            .collect(),
    }
}

/// The wire outcome for a flat permission answer.
pub(crate) fn permission_response(outcome: PermissionOutcome) -> RequestPermissionResponse {
    let outcome = match outcome {
        PermissionOutcome::Selected { option_id } => {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                agent_client_protocol::schema::v1::PermissionOptionId::new(option_id),
            ))
        }
        PermissionOutcome::Cancelled => RequestPermissionOutcome::Cancelled,
    };
    RequestPermissionResponse::new(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::schema::v1::ToolCallId;

    #[test]
    fn config_options_preserve_raw_and_typed_kinds() {
        let raw = parse_config_options(&json!({"configOptions": [
            {"id": "verbose", "name": "Verbose", "type": "boolean", "currentValue": false},
            {"id": "model", "name": "Model", "currentValue": "m-a",
             "options": [{"value": "m-a", "name": "A"}]},
            {"id": "mystery", "name": "Mystery", "currentValue": "x"}
        ]}));
        assert_eq!(raw[0].kind, "boolean");
        assert_eq!(raw[0].value, "false");
        assert_eq!(raw[1].kind, "select");
        assert_eq!(raw[1].choices.len(), 1);
        assert_eq!(
            raw[2].kind, "unknown",
            "an empty/missing choice list is not boolean evidence"
        );

        let typed = agent_client_protocol::schema::v1::SessionConfigOption::boolean(
            "verbose", "Verbose", true,
        );
        let translated = config_option_from_typed(&typed);
        assert_eq!(translated.kind, "boolean");
        assert_eq!(translated.value, "true");
    }

    fn call(raw_input: Value) -> ToolCall {
        ToolCall::new(ToolCallId::new("t1"), "Delegating").raw_input(raw_input)
    }

    #[test]
    fn delegate_brief_is_a_one_line_detail_at_call_time() {
        // The lane panel gets the model's generic "Delegating" title; the brief
        // is the ONLY thing that says what the subagent was asked to do until
        // its first child tool call arrives. goose sends it as multiline prose.
        let (_, detail) = tool_call_kind(&call(json!({
            "instructions": "Audit the backlog\n  and  draft a report",
            "source": "desktop",
            "subagent": "20261123_1",
        })));
        assert_eq!(detail, "Audit the backlog and draft a report");
        assert!(!detail.contains("subagent"), "{detail:?}");
        assert!(!detail.contains('\n'), "{detail:?}");
    }

    #[test]
    fn delegate_task_key_and_compact_fallback_stay_bounded() {
        let (_, detail) = tool_call_kind(&call(json!({
            "source": "cli",
            "task": "check the mail",
            "message": "ignored: a known earlier key wins",
        })));
        assert_eq!(detail, "check the mail");

        // A structured brief still gets a compact, bounded rendering — but no
        // server bookkeeping or unrecognised (possibly sensitive) arguments.
        let long = "x".repeat(500);
        let (_, detail) = tool_call_kind(&call(json!({
            "instructions": { "steps": [long] },
            "source": "cli",
            "apiKey": "do-not-show",
        })));
        assert!(detail.chars().count() <= 120, "{detail:?}");
        assert!(detail.contains("instructions"), "{detail:?}");
        assert!(!detail.contains("source"), "{detail:?}");
        assert!(!detail.contains("apiKey"), "{detail:?}");
    }

    #[test]
    fn shell_command_still_wins_over_every_brief_key() {
        let (_, detail) = tool_call_kind(&call(json!({
            "command": "ssh -v host",
            "description": "checking the banner",
            "instructions": "ignore this",
        })));
        assert_eq!(detail, "ssh -v host");
        assert!(matches!(
            tool_call_kind(&call(json!({"command": "ls"}))).0,
            ToolCallKind::Plain
        ));
    }

    fn chart_call(raw_input: Value) -> ToolCall {
        let mut meta = agent_client_protocol::schema::v1::Meta::new();
        meta.insert(
            "goose".to_string(),
            json!({ "toolCall": { "toolName": "autovisualiser__show_chart" } }),
        );
        call(raw_input).meta(meta)
    }

    #[test]
    fn show_chart_takes_the_flat_chart_data_spec() {
        // The shape goose's autovisualiser actually takes (measured 2026-12-24):
        // `{data: {type, datasets, labels?, title?, …}}`. Normalised to the flat
        // ChartData both clients render; no nested `data` wrapper is kept.
        let (kind, _) = tool_call_kind(&chart_call(json!({
            "data": {
                "type": "scatter",
                "title": "Opus equivalence",
                "subtitle": "best decode",
                "xAxisLabel": "AA composite",
                "yAxisLabel": "tokens/s",
                "datasets": [
                    { "label": "Opus 4.8", "data": [{ "x": 41.8, "y": 54.6 }] }
                ]
            }
        })));
        let ToolCallKind::Chart { spec } = kind else { panic!("expected a Chart, got {kind:?}") };
        let spec: Value = serde_json::from_str(&spec).unwrap();
        assert_eq!(spec["type"], "scatter");
        assert_eq!(spec["title"], "Opus equivalence");
        assert_eq!(spec["subtitle"], "best decode");
        assert_eq!(spec["xAxisLabel"], "AA composite");
        assert_eq!(spec["datasets"][0]["label"], "Opus 4.8");
        assert!(spec.get("data").is_none(), "flat spec, no Chart.js wrapper: {spec}");
    }

    #[test]
    fn show_chart_flattens_a_chartjs_config_and_a_string_data() {
        // A nested Chart.js config ({type, data:{labels, datasets}}, options title).
        let nested = tool_call_kind(&chart_call(json!({
            "data": {
                "type": "bar",
                "data": { "labels": ["a", "b"], "datasets": [{ "label": "S", "data": [1, 2] }] },
                "options": { "plugins": { "title": { "text": "Nested title" } } }
            }
        })));
        let ToolCallKind::Chart { spec } = nested.0 else { panic!("expected a Chart, got {nested:?}") };
        let spec: Value = serde_json::from_str(&spec).unwrap();
        assert_eq!(spec["type"], "bar");
        assert_eq!(spec["title"], "Nested title");
        assert_eq!(spec["datasets"][0]["data"][1], 2);
        assert_eq!(spec["labels"][0], "a");
        assert!(spec.get("data").is_none());

        // The model also sometimes JSON-encodes `data` as a string.
        let encoded = serde_json::to_string(&json!({
            "type": "line",
            "labels": ["x"],
            "datasets": [{ "label": "S", "data": [3] }]
        }))
        .unwrap();
        let from_string = tool_call_kind(&chart_call(json!({ "data": encoded })));
        assert!(matches!(from_string.0, ToolCallKind::Chart { .. }));
    }

    #[test]
    fn a_rejected_show_chart_call_stays_a_plain_tool_call() {
        // The two malformed shapes the model sent before it found the `data`
        // wrapper (2026-12-24): the server rejected both, but the old fallback
        // took the stray top-level `data` as the spec and drew blank cards.
        let arr = tool_call_kind(&chart_call(json!({
            "type": "scatter",
            "data": [{ "x": 1, "y": 2 }],
            "datasets": [{ "label": "Models", "data": [1, 2] }]
        })));
        assert!(
            matches!(arr.0, ToolCallKind::Plain),
            "stray array data: {arr:?}"
        );
        let map = tool_call_kind(&chart_call(json!({
            "type": "scatter",
            "data": { "models": [1, 2] },
            "datasets": [{ "label": "Models", "data": [1, 2] }]
        })));
        assert!(
            matches!(map.0, ToolCallKind::Plain),
            "stray map data: {map:?}"
        );
        // No `data` key at all (the first rejected attempts).
        let missing = tool_call_kind(&chart_call(json!({
            "type": "scatter",
            "datasets": [{ "label": "Models", "data": [1, 2] }]
        })));
        assert!(
            matches!(missing.0, ToolCallKind::Plain),
            "missing data: {missing:?}"
        );
        // An empty datasets array or a dataset without a `data` array is not a chart.
        let empty = tool_call_kind(&chart_call(
            json!({ "data": { "type": "bar", "datasets": [] } }),
        ));
        assert!(
            matches!(empty.0, ToolCallKind::Plain),
            "empty datasets: {empty:?}"
        );
        let no_data = tool_call_kind(&chart_call(json!({
            "data": { "type": "bar", "datasets": [{ "label": "S" }] }
        })));
        assert!(
            matches!(no_data.0, ToolCallKind::Plain),
            "dataset without data: {no_data:?}"
        );
        let unknown_type = tool_call_kind(&chart_call(json!({
            "data": { "type": "histogram", "datasets": [{ "label": "S", "data": [1] }] }
        })));
        assert!(
            matches!(unknown_type.0, ToolCallKind::Plain),
            "unknown type: {unknown_type:?}"
        );
        // A non-chart tool with a `data` argument is never a chart.
        let other_tool: ToolCall =
            call(json!({ "data": { "type": "bar", "datasets": [{ "label": "S", "data": [1] }] } }));
        assert!(matches!(tool_call_kind(&other_tool).0, ToolCallKind::Plain));
    }
}
