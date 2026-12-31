// SPDX-License-Identifier: AGPL-3.0-or-later

//! ACP parameter builders, timeout policy and shared RPC helpers.
//!
//! Every transport sends the same `initialize`, `session/new|load|prompt`
//! and list parameters; a field added here reaches both wires at once.

use super::*;

// ---------------------------------------------------------------------------
// ACP parameters
// ---------------------------------------------------------------------------

/// `initialize`: protocol v1 plus the client capabilities goose gates on.
///
/// `mcpHostCapabilities.extensions["io.modelcontextprotocol/ui"]` makes the
/// server's `host_supports_mcp_apps()` gate true; without it goose strips
/// `_meta.goose.mcpApp` and every app degrades to a plain tool chip.
/// `recipeParameterRequests` is required for parameterized recipe sessions.
/// Build the initialize request with optional Goose enrichment. The portable
/// discovery handshake always uses `false`; only a verified Goose retry uses
/// `true`, so a non-Goose server never receives `_meta.goose`.
pub(crate) fn initialize_params_for(enrich_goose: bool) -> Value {
    let mut params = json!({
        "protocolVersion": ProtocolVersion::V1,
        "clientInfo": {
            "name": "grouse",
            "version": crate::version::GROUSE_VERSION,
        },
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "elicitation": { "form": {} },
            "session": { "configOptions": { "boolean": {} } }
        }
    });
    if enrich_goose {
        params["clientCapabilities"]["_meta"] = Value::Object(goose_meta());
    }
    params
}

/// `initialize` as a typed request (the SDK path). Built from the SAME
/// capability declarations as [`initialize_params_for`] so the two cannot drift.
pub(crate) fn initialize_request_for(
    enrich_goose: bool,
) -> agent_client_protocol::schema::v1::InitializeRequest {
    let mut fs = FileSystemCapabilities::default();
    fs.read_text_file = false;
    fs.write_text_file = false;
    let mut caps = ClientCapabilities::new()
        .fs(fs)
        .elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::default()))
        .session(
            agent_client_protocol::schema::v1::ClientSessionCapabilities::new().config_options(
                agent_client_protocol::schema::v1::SessionConfigOptionsCapabilities::new().boolean(
                    agent_client_protocol::schema::v1::BooleanConfigOptionCapabilities::new(),
                ),
            ),
        );
    if enrich_goose {
        caps.meta = Some(goose_meta());
    }
    agent_client_protocol::schema::v1::InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(caps)
        .client_info(Implementation::new("grouse", crate::version::GROUSE_VERSION))
}

fn goose_meta() -> Map<String, Value> {
    let mut goose = Map::new();
    goose.insert("customNotifications".into(), Value::Bool(true));
    goose.insert("recipeParameterRequests".into(), Value::Bool(true));
    goose.insert("toolCallLabelEnrichment".into(), Value::Bool(true));
    goose.insert(
        "mcpHostCapabilities".into(),
        json!({ "extensions": { "io.modelcontextprotocol/ui": {
            "mimeTypes": ["text/html;profile=mcp-app"] } } }),
    );
    let mut meta = Map::new();
    meta.insert("goose".into(), Value::Object(goose));
    meta
}

/// How many `session/list` pages a single refresh will walk.
///
/// 50 rows a page, so this is a 2,000-session ceiling — far past anything this box
/// has (167 real chats), and a bound the loop needs so a server that hands back a
/// cursor it never exhausts cannot spin forever.
pub(crate) const SESSION_LIST_MAX_PAGES: usize = 40;

/// `session/list`: user + ACP sessions only (the desktop's `listSessions`).
///
/// `cursor` asks for the page after a previous reply's `nextCursor`. Callers follow
/// it to the end (`Core::list_sessions`): one page is 50 rows ordered by last
/// message, and this box's Assistant thread chats and scheduled runs fill that page
/// on their own, so a project's own conversations fall off the bottom and a client
/// grouping by project draws one row where there used to be five.
pub(crate) fn session_list_params(cursor: Option<&str>, tags: &[(String, String)]) -> Value {
    let mut meta = Map::new();
    meta.insert(
        "types".into(),
        Value::Array(vec![
            Value::String("user".into()),
            Value::String("acp".into()),
        ]),
    );
    if !tags.is_empty() {
        let mut wanted = Map::new();
        for (key, value) in tags {
            wanted.insert(key.clone(), Value::String(value.clone()));
        }
        meta.insert("tags".into(), Value::Object(wanted));
    }
    let mut params = json!({ "_meta": Value::Object(meta) });
    if let Some(cursor) = cursor.filter(|c| !c.is_empty()) {
        params["cursor"] = Value::String(cursor.to_string());
    }
    params
}

/// Endpoint-aware variant: plain ACP does not understand Goose's `types` or
/// tag-filter metadata. Goose retains the existing shape unchanged.
pub(crate) fn session_list_params_for_endpoint(
    cursor: Option<&str>,
    tags: &[(String, String)],
    goose: bool,
) -> Value {
    let mut params = session_list_params(cursor, tags);
    if !goose {
        if let Some(object) = params.as_object_mut() {
            object.remove("_meta");
        }
    }
    params
}

/// The same filter as a typed `ListSessionsRequest` meta map (the SDK's typed
/// request path). `tags` narrows the list to sessions carrying every pair — the
/// only read a tag has (`session/list` never returns one on a row).
pub(crate) fn session_list_meta(tags: &[(String, String)]) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert(
        "types".into(),
        Value::Array(vec![
            Value::String("user".into()),
            Value::String("acp".into()),
        ]),
    );
    if !tags.is_empty() {
        let mut wanted = Map::new();
        for (key, value) in tags {
            wanted.insert(key.clone(), Value::String(value.clone()));
        }
        meta.insert("tags".into(), Value::Object(wanted));
    }
    meta
}

/// Typed-list variant for transports that do not negotiate Goose metadata.
pub(crate) fn session_list_meta_for_endpoint(
    tags: &[(String, String)],
    goose: bool,
) -> Map<String, Value> {
    if goose {
        session_list_meta(tags)
    } else {
        Map::new()
    }
}

/// The tag key that carries a session's project, for the migration off
/// `_meta.projectId`.
///
/// goose is moving project association out of the server and has shipped the first
/// half of client-owned session metadata (`session/new` `_meta.tags`, a flat string
/// map, filtered server-side; aaif-goose/goose#13173, tracked here as grouse#5 /
/// upstream #13014). So a project is written BOTH ways while the server still
/// honours the column, and read column-first with the tag as the fallback — the
/// order matters because `projectId` is what makes goose inject the project's
/// instructions, which a tag cannot do.
///
/// Namespaced deliberately: `grouse.` is ours, the same ownership rule
/// #13014 asks goose to enforce, so a bare `project` from another client (or from
/// goose itself, later) cannot collide with it.
pub const PROJECT_TAG_KEY: &str = "grouse.project";

/// The tag key that carries a session's MODE — `dev` or `chat`.
///
/// A mode is a client-owned profile (a tag), not a goose feature: goose stores it
/// and filters on it, nothing else. **It is fixed at creation**, because the server
/// we speak to exposes `_meta.tags` on `session/new` and as a `session/list` filter
/// but older rows may omit tags and there is no mutation method — so there is
/// nothing to update a mode WITH. Flipping a mode in place waits on upstream.
/// An absent tag is not proof of chat until a complete filtered walk proves it.
pub const MODE_TAG_KEY: &str = "grouse.mode";

/// The one non-default mode: a chat that opens the dev-only surface (the advisor today,
/// a changes panel next). Named because several call sites compare
/// against it — the advisor's turn-end trigger among them — and a string literal per
/// site is how a typo becomes "the feature silently never runs".
pub const DEV_MODE: &str = "dev";

/// The modes this client knows: `chat` (the default, and what an absent tag means)
/// or `dev`.
///
/// Closed on purpose: the only way to learn a session's mode is to ask which
/// sessions carry each value (one filtered `session/list` per value), so an open
/// vocabulary would cost a walk per word.
pub const MODE_VALUES: &[&str] = &[DEFAULT_MODE, DEV_MODE];

/// The default mode is used only after every non-default filtered walk succeeds;
/// the complement is then known to be chat. An absent tag alone is unknown.
pub const DEFAULT_MODE: &str = "chat";

/// The mode is not known when tag support or a complete mode walk is absent.
/// Never turn that ambiguity into a dev chat (or into a normal chat) merely to
/// give the UI a value it can render.
pub const UNKNOWN_MODE: &str = "unknown";

/// A filtered list proves tag filtering only when it returns a nonempty strict
/// subset of the unfiltered session ids. Empty results are inconclusive (the
/// tag may simply have no matches), and an unchanged result is the signature of
/// an ignored filter. Both fail closed.
pub(crate) fn strict_tag_subset(
    all: &std::collections::HashSet<String>,
    filtered: &std::collections::HashSet<String>,
) -> bool {
    !all.is_empty()
        && !filtered.is_empty()
        && filtered.len() < all.len()
        && filtered.is_subset(all)
}

pub(crate) fn session_ids_from_values(rows: &[Value]) -> std::collections::HashSet<String> {
    rows.iter()
        .filter_map(|row| row.get("sessionId").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}


/// The three independent gates for Grouse metadata on `session/new`.
/// Goose identity, the client feature switch, and proven tag support are not
/// interchangeable: all three are required before a Grouse tag is written.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SessionNewGates {
    pub features: bool,
    pub goose_support: bool,
    pub tags_supported: bool,
}

impl SessionNewGates {
    pub(crate) const fn new(features: bool, goose_support: bool, tags_supported: bool) -> Self {
        Self {
            features,
            goose_support,
            tags_supported,
        }
    }
}

/// `session/new`. `_meta.client` present ⇒ goose's `SessionType::User`, so the
/// desktop/CLI can see these chats. `recipeId` starts a recipe session. Grouse
/// project association is written only as `_meta.tags[PROJECT_TAG_KEY]`; the
/// legacy Goose `projectId` field is never emitted.
pub(crate) fn session_new_params(
    client_id: &str,
    cwd: &str,
    recipe_id: Option<&str>,
    project_id: Option<&str>,
    mode: Option<&str>,
    gates: SessionNewGates,
) -> Value {
    let SessionNewGates {
        features,
        goose_support,
        tags_supported,
    } = gates;
    let mut meta = Map::new();
    if goose_support {
        meta.insert("client".into(), Value::String(client_id.to_string()));
    }
    if goose_support {
        if let Some(recipe) = recipe_id.filter(|r| !r.is_empty()) {
            meta.insert("recipeId".into(), Value::String(recipe.to_string()));
        }
    }
    let project = project_id.map(str::trim).filter(|p| !p.is_empty());
    // An unknown mode is dropped rather than stored: a typo would otherwise become
    // a tag nothing filters on, invisible to every UI.
    let mode = mode
        .map(str::trim)
        .filter(|m| MODE_VALUES.contains(m));
    // Grouse projects are tag-only. Never emit Goose's legacy projectId:
    // callers must prove tag filtering before requesting a project session.
    // The forward-compatible half, used only after a strict-subset probe proves
    // that the server stores and filters these tags. Unknown support deliberately
    // takes the legacy path instead of relying on a server to ignore the keys.
    if goose_support && features && tags_supported && (project.is_some() || mode.is_some()) {
        let mut tags = Map::new();
        if let Some(project) = project {
            tags.insert(PROJECT_TAG_KEY.to_string(), Value::String(project.to_string()));
        }
        if let Some(mode) = mode {
            tags.insert(MODE_TAG_KEY.to_string(), Value::String(mode.to_string()));
        }
        meta.insert("tags".into(), Value::Object(tags));
    }
    let mut params = json!({
        "cwd": cwd,
        "mcpServers": [],
    });
    if !meta.is_empty() {
        params["_meta"] = Value::Object(meta);
    }
    params
}

/// Build `session/new` params for the tag-only project association path.
///
/// Grouse project chats never set the legacy `projectId` column: Goose's
/// `ProjectOperation` would inject its old project instructions in addition to the
/// Grouse-owned instructions. The `grouse.project` tag remains available for
/// `session/list` filtering. Endpoints without proven tag support must refuse
/// project creation rather than use the legacy behavior.
pub(crate) fn session_new_params_tag_only(
    client_id: &str,
    cwd: &str,
    recipe_id: Option<&str>,
    project_id: Option<&str>,
    mode: Option<&str>,
    gates: SessionNewGates,
) -> Value {
    let mut params = session_new_params(
        client_id,
        cwd,
        recipe_id,
        project_id,
        mode,
        gates,
    );
    if gates.features && gates.goose_support && gates.tags_supported {
        if let Some(meta) = params.get_mut("_meta").and_then(Value::as_object_mut) {
            meta.remove("projectId");
        }
    }
    params
}

/// Merge organising tags into `session/new` params' `_meta.tags`, keeping any already
/// there (`grouse.project`, `grouse.mode`). Blank keys or values are dropped: a tag
/// nothing can filter on is worse than none.
pub(crate) fn add_tags(params: &mut Value, tags: &[(String, String)]) {
    let Some(meta) = params.get_mut("_meta").and_then(Value::as_object_mut) else {
        return;
    };
    let bag = meta.entry("tags").or_insert_with(|| Value::Object(Map::new()));
    let Some(bag) = bag.as_object_mut() else { return };
    for (key, value) in tags {
        let (key, value) = (key.trim(), value.trim());
        if !key.is_empty() && !value.is_empty() {
            bag.insert(key.to_string(), Value::String(value.to_string()));
        }
    }
}

/// A session's Grouse project, from a `session/list` entry's `_meta`.
///
/// Only `grouse.project` is authoritative. Goose's legacy `projectId` column is
/// deliberately ignored: this client has no legacy project fallback. Blank tags
/// count as absent, and unrelated tags are ignored.
pub(crate) fn project_from_meta(meta: Option<&Map<String, Value>>) -> Option<String> {
    let meta = meta?;
    meta
        .get("tags")
        .and_then(Value::as_object)
        .and_then(|tags| tags.get(PROJECT_TAG_KEY))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|project| !project.is_empty())
        .map(str::to_string)
}

/// Read a mode only when the endpoint is Goose and the row actually carries a
/// mode tag. A malformed or unknown value is unknown, never silently chat.
pub(crate) fn mode_from_meta(
    meta: Option<&Map<String, Value>>,
    goose: bool,
) -> Option<String> {
    if !goose {
        return None;
    }
    let value = meta?
        .get("tags")?
        .as_object()?
        .get(MODE_TAG_KEY)?
        .as_str()?
        .trim();
    if MODE_VALUES.contains(&value) || value == UNKNOWN_MODE {
        Some(value.to_string())
    } else {
        Some(UNKNOWN_MODE.to_string())
    }
}

/// Resolve a project's display name from `sources/list`. The project ID is the
/// fallback when the source is absent or the lookup fails.
fn project_name_from_sources(reply: &Value, project_id: &str) -> String {
    let Some(sources) = reply.get("sources").and_then(Value::as_array) else {
        return project_id.to_string();
    };
    for source in sources {
        let path = source.get("path").and_then(Value::as_str).unwrap_or("");
        let slug = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        let slug = slug.strip_suffix(".md").unwrap_or(slug);
        let matches = source
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id == project_id)
            || path == project_id
            || slug == project_id
            || source
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name == project_id);
        if matches {
            if let Some(name) = source
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                return name.to_string();
            }
        }
    }
    project_id.to_string()
}

fn format_project_prompt(project_id: &str, project_name: &str, instructions: &str) -> String {
    let mut text = format!("# Grouse project chat: {project_name}\n\nProject ID: {project_id}");
    if !instructions.is_empty() {
        text.push_str("\n\n");
        text.push_str(instructions);
    }
    text.push_str(&format!(
        "\n\n## Project memory\nProject memories for this project are in grouse-tools, not in this chat. Read them with `grouse-tools__project_memory_read` using `projectId: \"{project_id}\"` and `key` (usually `\"notes\"`). Use `grouse-tools__project_memory_update` with the same project ID to update them."
    ));
    text
}

/// Build the keyed project prompt extra. Looking up the display name is
/// best-effort: an older server or a failed sources/list must not suppress the
/// project instructions or prevent session creation.
pub(crate) async fn project_prompt_text(
    owner: &dyn ChatEndpoint,
    project_id: &str,
    instructions: &str,
) -> String {
    let project_name = match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        request(
            owner,
            "_goose/unstable/sources/list",
            json!({"type": "project"}),
        ),
    )
    .await
    {
        Ok(Ok(reply)) => project_name_from_sources(&reply, project_id),
        _ => project_id.to_string(),
    };
    format_project_prompt(project_id, &project_name, instructions)
}

/// `session/load`. `mcpServers` is REQUIRED by goose's deserializer. A
/// `replay_tail` bounds the replay (0 = server-defined minimum); callers pass
/// it only when the cached transcript provably covers the session's state.
pub(crate) fn session_load_params(wire_id: &str, cwd: &str, replay_tail: Option<usize>) -> Value {
    let mut params = json!({
        "sessionId": wire_id,
        "cwd": cwd,
        "mcpServers": [],
    });
    if let Some(tail) = replay_tail {
        params["_meta"] = json!({ "replayTail": tail });
    }
    params
}

/// `session/prompt`. `wire_id` is the endpoint's raw id.
pub(crate) fn prompt_params(prompt: &Prompt, wire_id: &str) -> Value {
    let blocks = prompt
        .blocks
        .iter()
        .map(|block| match block {
            PromptBlock::Text { text } => json!({ "type": "text", "text": text }),
            PromptBlock::Image { mime_type, data } => {
                json!({ "type": "image", "mimeType": mime_type, "data": data })
            }
            PromptBlock::Resource {
                uri,
                mime_type,
                text,
                blob,
            } => {
                let mut resource = json!({ "uri": uri, "mimeType": mime_type });
                if let Some(text) = text {
                    resource["text"] = Value::String(text.clone());
                }
                if let Some(blob) = blob {
                    resource["blob"] = Value::String(blob.clone());
                }
                json!({ "type": "resource", "resource": resource })
            }
            PromptBlock::Link {
                uri,
                name,
                mime_type,
            } => json!({
                "type": "resource_link",
                "uri": uri,
                "name": name,
                "mimeType": mime_type,
            }),
        })
        .collect::<Vec<_>>();
    json!({ "sessionId": wire_id, "prompt": blocks })
}

/// Control RPCs are bounded; a prompt is not (the reply IS the turn's end).
/// One timeout table for every transport.
pub(crate) fn rpc_timeout(method: &str) -> Option<Duration> {
    match method {
        // The reply IS the turn's end; a long agent run is not a hang.
        "session/prompt" => None,
        // A full replay of a long session can take minutes; the transport's
        // own failure path reports a dead link.
        "session/load" => None,
        // The context report tokenizes every message in the conversation with
        // goose's local tokenizer — seconds on a 600k-token chat, and a roam peer
        // has to do that on the other machine and send it back. The 30s default
        // cut it off exactly where it was most useful.
        "_goose/unstable/context/report" => Some(Duration::from_secs(120)),
        // The inventory refresh waits for every configured provider to fetch its
        // live model list (goose joins its spawn tasks before replying) — a slow
        // provider is not a hung wire.
        "_goose/unstable/providers/inventory/refresh" => Some(Duration::from_secs(120)),
        _ => Some(Duration::from_secs(30)),
    }
}

/// How long a `session/load` may go unanswered before the open is reported as a
/// FAILURE.
///
/// Deliberately not part of [`rpc_timeout`] (which answers `None` here): a full
/// replay of a long session can honestly take minutes, so a short cap would fail
/// loads that would have worked. But "no bound at all" is what turned one
/// unanswered load into a chat that can never open again: the await holds the
/// store's load slot (`TranscriptStore::begin_load`), so every retry of the SAME
/// chat queues behind the first one, the client's spinner never resolves, and no
/// listener event is ever emitted to say why — the roam "this chat will not load"
/// report. Ten minutes is far past any replay this client asks for and still
/// converts "forever" into a message the user can act on.
pub(crate) static LOAD_TIMEOUT_SECS: AtomicU64 = AtomicU64::new(600);

/// The same for a load that replays the WHOLE session (no tail): a resync's
/// in-place rebuild, or the merge-gap fallback. Those are not user-initiated and
/// they FREEZE the chat while they wait — the store's emissions are held until
/// the replay ends, so every row the live turn produces is swallowed and the
/// screen stops updating (the "nothing shows until I refresh" report). Two
/// minutes is far longer than a real full replay needs and short enough that a
/// chat recovers instead of sitting dead behind a load that will never answer.
pub(crate) static REBUILD_TIMEOUT_SECS: AtomicU64 = AtomicU64::new(120);

fn load_timeout(full: bool) -> Duration {
    let secs = if full {
        REBUILD_TIMEOUT_SECS.load(Ordering::SeqCst)
    } else {
        LOAD_TIMEOUT_SECS.load(Ordering::SeqCst)
    };
    Duration::from_secs(secs)
}

/// `session/load` with the bounded wait above. Both wires go through this, so a
/// load that is never answered fails the same way everywhere and the caller can
/// report an open failure the client can retry.
pub(crate) async fn load_request(
    endpoint: &dyn ChatEndpoint,
    key: &str,
    cwd: &str,
    tail: Option<usize>,
) -> Result<Value, AcpError> {
    if !endpoint.supports_load_session() {
        return Err(AcpError::method_not_found()
            .data("session/load is not supported by this ACP endpoint"));
    }
    let limit = load_timeout(tail.is_none());
    match tokio::time::timeout(
        limit,
        endpoint.request("session/load", session_load_params(key, cwd, tail)),
    )
    .await
    {
        Ok(reply) => reply,
        Err(_) => Err(AcpError::internal_error().data(format!(
            "session/load gave no answer in {}s (the host is busy with another turn, or the link \
             is half-open) — open the chat again to retry",
            limit.as_secs()
        ))),
    }
}

/// Probe Goose unstable-method support once per endpoint before enabling it.
/// A read-only config read is used because it needs no session and has a small
/// response. Method errors disable the feature immediately; a timeout gets one
/// bounded retry and then disables it. Plain endpoints never reach this probe.
pub(crate) async fn probe_goose_support(
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
) -> bool {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
    for attempt in 0..2 {
        let message = match agent_client_protocol::UntypedMessage::new(
            "_goose/unstable/config/read-all",
            json!({}),
        ) {
            Ok(message) => message,
            Err(_) => return false,
        };
        match tokio::time::timeout(PROBE_TIMEOUT, cx.send_request(message).block_task()).await {
            Ok(Ok(_)) => return true,
            Ok(Err(_)) => return false,
            Err(_) if attempt == 0 => continue,
            Err(_) => return false,
        }
    }
    false
}

/// Refuse Goose-only RPCs on an endpoint that did not advertise Goose support.
/// The check is per connection: global Grouse feature switches cannot make a
/// plain ACP server receive `_goose/*` calls.
pub(crate) fn ensure_rpc_supported(method: &str, supports_goose: bool) -> Result<(), AcpError> {
    if method.starts_with("_goose/") && !supports_goose {
        return Err(AcpError::method_not_found()
            .data(format!("{method} is not supported by this ACP endpoint")));
    }
    Ok(())
}

/// At most standard → enriched → standard discovery may be attempted for one
/// connection. An endpoint that changes identity between those attempts must not
/// be able to make the client alternate forever.
pub(crate) const MAX_GOOSE_ENRICHMENT_RETRIES: u8 = 2;

/// Decide whether the next initialize must change its Goose-enrichment mode.
/// A verified Goose endpoint discovered in standard mode needs one enriched
/// retry. An enriched attempt that instead sees a plain identity, or cannot
/// verify Goose again, must fall back to standard ACP; continuing with the old
/// enriched mode would send Goose metadata and RPCs to a plain endpoint.
pub(crate) fn goose_enrichment_retry_target(
    capabilities: &super::ServerCapabilities,
    enrich_goose: bool,
) -> Option<bool> {
    if enrich_goose && capabilities.goose_support != Some(true) {
        Some(false)
    } else if !enrich_goose && capabilities.goose_support == Some(true) {
        Some(true)
    } else {
        None
    }
}

/// Internal control-flow marker used to retry initialization with the requested
/// Goose-enrichment mode. It is never sent to the server.
pub(crate) fn goose_enrichment_retry_for(enrich_goose: bool) -> AcpError {
    AcpError::internal_error().data(json!({
        "grouse_enrichment_retry": true,
        "enrichGoose": enrich_goose,
    }))
}

pub(crate) fn goose_enrichment_retry_target_from_error(error: &AcpError) -> Option<bool> {
    let data = error.data.as_ref()?;
    if !data.get("grouse_enrichment_retry")?.as_bool()? {
        return None;
    }
    data.get("enrichGoose")?.as_bool()
}

pub(crate) fn is_goose_enrichment_retry(error: &AcpError) -> bool {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("grouse_enrichment_retry"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// Terminal negotiation failure: the peer must not re-enter ordinary reconnects
/// with a fresh capability budget after an identity oscillation.
pub(crate) fn goose_enrichment_exhausted() -> AcpError {
    AcpError::internal_error().data(json!({ "grouse_enrichment_exhausted": true }))
}

pub(crate) fn is_goose_enrichment_exhausted(error: &AcpError) -> bool {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("grouse_enrichment_exhausted"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// One request with the shared timeout policy. A prompt waits for the turn;
/// every control call is bounded so a hung peer cannot pin an intent.
pub(crate) async fn request(
    owner: &dyn ChatEndpoint,
    method: &str,
    params: Value,
) -> Result<Value, AcpError> {
    ensure_rpc_supported(method, owner.supports_goose())?;
    let fut = owner.request(method, params);
    match rpc_timeout(method) {
        Some(limit) => tokio::time::timeout(limit, fut)
            .await
            .map_err(|_| AcpError::internal_error().data(format!("{method} timed out")))?,
        None => fut.await,
    }
}

/// Transport-neutral, complete `session/list` walk used for server-side
/// association checks. A partial walk is never treated as authoritative.
pub(crate) async fn walk_endpoint_sessions(
    owner: &dyn ChatEndpoint,
    tags: &[(String, String)],
    goose: bool,
) -> Option<Vec<Value>> {
    if !owner
        .server_capabilities()
        .is_some_and(|capabilities| capabilities.session_list)
    {
        return None;
    }
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cursor = None;
    let mut complete = false;
    for _ in 0..SESSION_LIST_MAX_PAGES {
        let reply = request(
            owner,
            "session/list",
            session_list_params_for_endpoint(cursor.as_deref(), tags, goose),
        )
        .await
        .ok()?;
        if let Some(page) = reply.get("sessions").and_then(Value::as_array) {
            for row in page {
                let id = row
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if seen.insert(id) {
                    rows.push(row.clone());
                }
            }
        }
        match reply.get("nextCursor").and_then(Value::as_str) {
            Some(next) if !next.is_empty() => cursor = Some(next.to_string()),
            _ => {
                complete = true;
                break;
            }
        }
    }
    complete.then_some(rows)
}

pub(crate) type ProjectTagClaims =
    std::collections::HashMap<String, std::collections::HashSet<String>>;

pub(crate) fn project_claims_by_session(claims: &ProjectTagClaims) -> HashMap<String, String> {
    let mut by_session = HashMap::new();
    for (project, ids) in claims {
        for id in ids {
            by_session.insert(id.clone(), project.clone());
        }
    }
    by_session
}

pub(crate) fn apply_project_claims(
    sessions: &mut [crate::SessionSummary],
    claims: &HashMap<String, String>,
) {
    for session in sessions {
        // There is no legacy fallback: a row is filed only when a fresh tag
        // claim names it. Any legacy value is replaced by that evidence (or
        // cleared when the claim is absent).
        session.project_id = claims.get(&session.id).cloned();
    }
}

/// Read project membership from Goose's tag-filtered session lists. Ordinary
/// session/list rows do not carry Grouse tags, so a row's missing projectId is
/// not evidence that the chat is unfiled. Every claim comes from a fresh,
/// complete filtered walk on the same endpoint generation as the baseline.
pub(crate) async fn project_tag_claims(
    owner: &dyn ChatEndpoint,
    all_ids: &std::collections::HashSet<String>,
) -> ProjectTagClaims {
    let mut claims = ProjectTagClaims::new();
    if all_ids.is_empty()
        || !owner.supports_goose()
        || !owner
            .server_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tags())
    {
        return claims;
    }
    let generation = owner.connection_generation();
    let current = || {
        owner.connection_generation() == generation
            && owner.supports_goose()
            && owner
                .server_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tags())
    };
    let reply = match request(
        owner,
        "_goose/unstable/sources/list",
        json!({"type": "project"}),
    )
    .await
    {
        Ok(reply) => reply,
        Err(_) => return claims,
    };
    let Some(sources) = reply.get("sources").and_then(Value::as_array) else {
        return claims;
    };
    let mut projects = std::collections::BTreeSet::new();
    for source in sources {
        let name = source
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let path_slug = source
            .get("path")
            .and_then(Value::as_str)
            .map(|path| {
                path.rsplit('/')
                    .next()
                    .unwrap_or(path)
                    .strip_suffix(".md")
                    .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path))
                    .to_string()
            })
            .filter(|slug| !slug.is_empty());
        let project = match (name, path_slug) {
            (Some(name), _) if !name.contains('/') && !name.ends_with(".md") => {
                name.to_string()
            }
            (_, Some(slug)) => slug,
            (Some(name), None) => name.to_string(),
            (None, None) => continue,
        };
        projects.insert(project);
    }
    for project in projects {
        if !current() {
            return ProjectTagClaims::new();
        }
        let filter = [(PROJECT_TAG_KEY.to_string(), project.clone())];
        let Some(rows) = walk_endpoint_sessions(owner, &filter, true).await else {
            // One failed project walk must not turn into a claim or erase other
            // freshly-proven claims. The next full list refresh retries it.
            continue;
        };
        if !current() {
            return ProjectTagClaims::new();
        }
        let filtered = session_ids_from_values(&rows);
        // An ignored filter returns the baseline (or foreign IDs); neither is
        // membership evidence. An empty result is valid once filtering itself
        // has been proven by the connection's positive control.
        if !filtered.is_subset(all_ids)
            || (!filtered.is_empty() && filtered.len() >= all_ids.len())
        {
            continue;
        }
        claims.insert(project, filtered);
    }
    claims
}

/// Fresh membership for one project, used by instruction fan-out. Unlike the
/// UI's directory claims, this performs its own baseline and filtered walks so
/// a partial session-list refresh can never authorize a write.
pub(crate) async fn project_session_ids(
    owner: &dyn ChatEndpoint,
    project_id: &str,
) -> Option<std::collections::HashSet<String>> {
    if project_id.trim().is_empty()
        || !owner.supports_goose()
        || !owner
            .server_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tags())
    {
        return None;
    }
    let generation = owner.connection_generation();
    let current = || {
        owner.connection_generation() == generation
            && owner.supports_goose()
            && owner
                .server_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tags())
    };
    let all = walk_endpoint_sessions(owner, &[], true).await?;
    if !current() {
        return None;
    }
    let filter = [(PROJECT_TAG_KEY.to_string(), project_id.to_string())];
    let filtered = walk_endpoint_sessions(owner, &filter, true).await?;
    if !current() {
        return None;
    }
    let all_ids = session_ids_from_values(&all);
    let filtered_ids = session_ids_from_values(&filtered);
    if all_ids.is_empty()
        || !filtered_ids.is_subset(&all_ids)
        || (!filtered_ids.is_empty() && filtered_ids.len() >= all_ids.len())
    {
        return None;
    }
    Some(filtered_ids)
}

/// Pure association proof shared by the async server check and its regressions.
/// A legacy column on the target always selects Goose's old instruction path;
/// otherwise an explicit tag is direct evidence, or a filtered walk must be a
/// nonempty strict subset of the unfiltered walk.
pub(crate) fn project_association_proof(
    all: &[Value],
    filtered: &[Value],
    wire_session_id: &str,
    project_id: &str,
) -> bool {
    let Some(target) = filtered
        .iter()
        .find(|row| row.get("sessionId").and_then(Value::as_str) == Some(wire_session_id))
    else {
        return false;
    };
    if target
        .get("_meta")
        .and_then(|meta| meta.get("projectId"))
        .and_then(Value::as_str)
        .is_some_and(|project| !project.trim().is_empty())
    {
        return false;
    }
    if target
        .pointer("/_meta/tags/grouse.project")
        .and_then(Value::as_str)
        .map(str::trim)
        == Some(project_id)
    {
        return true;
    }
    strict_tag_subset(
        &session_ids_from_values(all),
        &session_ids_from_values(filtered),
    )
}

/// Confirm that a session is a Grouse tag-only member of `project_id` on the
/// owning server. An ignored filter or an empty project result is refused.
pub(crate) async fn confirm_project_association(
    owner: &dyn ChatEndpoint,
    wire_session_id: &str,
    project_id: &str,
) -> bool {
    if !owner.supports_goose()
        || !owner
            .server_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tags())
        || project_id.trim().is_empty()
    {
        return false;
    }
    let generation = owner.connection_generation();
    let current = || {
        owner.connection_generation() == generation
            && owner.supports_goose()
            && owner
                .server_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tags())
    };
    if !current() {
        return false;
    }
    let filter = [(
        PROJECT_TAG_KEY.to_string(),
        project_id.to_string(),
    )];
    let filtered = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        walk_endpoint_sessions(owner, &filter, true),
    )
    .await
    {
        Ok(Some(rows)) => rows,
        _ => return false,
    };
    if !current() {
        return false;
    }
    // A direct tag needs no second walk. If it is not direct evidence, fetch
    // the baseline and require the strict-subset proof.
    if project_association_proof(&[], &filtered, wire_session_id, project_id) {
        return true;
    }
    let all = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        walk_endpoint_sessions(owner, &[], true),
    )
    .await
    {
        Ok(Some(rows)) => rows,
        _ => return false,
    };
    if !current() {
        return false;
    }
    project_association_proof(&all, &filtered, wire_session_id, project_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_builders_advertise_boolean_config_options() {
        for request in [
            initialize_params_for(false),
            serde_json::to_value(initialize_request_for(false)).unwrap(),
        ] {
            assert_eq!(
                request
                    .pointer("/clientCapabilities/session/configOptions/boolean")
                    .and_then(Value::as_object)
                    .map(|capabilities| capabilities.is_empty()),
                Some(true)
            );
        }
    }

    #[test]
    fn goose_enrichment_retry_is_fail_closed_on_identity_change() {
        let plain = super::ServerCapabilities {
            goose_support: Some(false),
            ..Default::default()
        };
        let goose = super::ServerCapabilities {
            goose_support: Some(true),
            ..Default::default()
        };
        assert_eq!(
            goose_enrichment_retry_target(&plain, true),
            Some(false),
            "an enriched attempt that sees plain ACP must fall back"
        );
        assert_eq!(goose_enrichment_retry_target(&plain, false), None);
        assert_eq!(
            goose_enrichment_retry_target(&goose, false),
            Some(true),
            "a verified standard discovery needs one enriched retry"
        );
        assert_eq!(goose_enrichment_retry_target(&goose, true), None);

        let marker = goose_enrichment_retry_for(false);
        assert!(is_goose_enrichment_retry(&marker));
        assert_eq!(goose_enrichment_retry_target_from_error(&marker), Some(false));
        assert_eq!(MAX_GOOSE_ENRICHMENT_RETRIES, 2);
    }

    #[test]
    fn project_prompt_contains_project_identity_name_and_instructions() {
        let prompt = format_project_prompt("alpha", "Alpha Project", "Be precise.");
        assert!(prompt.starts_with("# Grouse project chat: Alpha Project\n\nProject ID: alpha\n\nBe precise."));
        assert!(prompt.contains("grouse-tools__project_memory_read"));
        assert!(prompt.contains("projectId: \"alpha\""));
        let empty = format_project_prompt("alpha", "Alpha Project", "");
        assert!(empty.starts_with("# Grouse project chat: Alpha Project\n\nProject ID: alpha"));
        assert!(empty.contains("grouse-tools__project_memory_read"));
    }

    #[test]
    fn project_name_lookup_matches_source_slug_and_falls_back_to_id() {
        let reply = json!({
            "sources": [
                {"path": "projects/alpha.md", "name": "Alpha Project"},
                {"path": "projects/beta.md", "name": "Beta Project"}
            ]
        });
        assert_eq!(project_name_from_sources(&reply, "alpha"), "Alpha Project");
        assert_eq!(project_name_from_sources(&reply, "beta"), "Beta Project");
        assert_eq!(
            project_name_from_sources(&reply, "projects/alpha.md"),
            "Alpha Project"
        );
        assert_eq!(project_name_from_sources(&reply, "missing"), "missing");
        assert_eq!(project_name_from_sources(&json!({}), "alpha"), "alpha");
    }

    #[test]
    fn project_association_proof_separates_tags_legacy_and_ignored_filters() {
        let all = vec![
            json!({"sessionId": "s1", "_meta": {"projectId": "alpha"}}),
            json!({"sessionId": "s2", "_meta": {}}),
        ];
        let tagged = vec![json!({
            "sessionId": "s2",
            "_meta": {"tags": {"grouse.project": "alpha"}}
        })];
        assert!(project_association_proof(&[], &tagged, "s2", "alpha"));

        let untagged = vec![json!({"sessionId": "s2", "_meta": {}})];
        assert!(project_association_proof(&all, &untagged, "s2", "alpha"));
        assert!(!project_association_proof(&all, &all, "s2", "alpha"));
        assert!(!project_association_proof(&all, &untagged, "missing", "alpha"));

        let legacy = vec![json!({"sessionId": "s1", "_meta": {"projectId": "alpha"}})];
        assert!(!project_association_proof(&all, &legacy, "s1", "alpha"));
        let both = vec![json!({
            "sessionId": "s1",
            "_meta": {
                "projectId": "alpha",
                "tags": {"grouse.project": "alpha"}
            }
        })];
        assert!(!project_association_proof(&all, &both, "s1", "alpha"));
    }

    #[test]
    fn tag_proof_requires_a_nonempty_strict_subset() {
        let all = std::collections::HashSet::from([
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
        ]);
        let subset = std::collections::HashSet::from(["b".to_string()]);
        assert!(strict_tag_subset(&all, &subset));
        assert!(!strict_tag_subset(&all, &std::collections::HashSet::new()));
        assert!(!strict_tag_subset(&all, &all));
        let foreign = std::collections::HashSet::from(["other".to_string()]);
        assert!(!strict_tag_subset(&all, &foreign));
    }

    struct ProjectEndpoint;

    impl ChatEndpoint for ProjectEndpoint {
        fn request(
            &self,
            method: &str,
            _params: Value,
        ) -> futures::future::BoxFuture<'static, Result<Value, AcpError>> {
            assert_eq!(method, "_goose/unstable/sources/list");
            Box::pin(async {
                Ok(json!({
                    "sources": [{"path": "projects/alpha.md", "name": "Alpha Project"}]
                }))
            })
        }

        fn notify(&self, _method: &str, _params: Value) -> Result<(), AcpError> {
            Ok(())
        }

        fn wire_id(&self, display: &str) -> String {
            display.to_string()
        }

        fn accepts_prompt(&self) -> bool {
            true
        }

        fn label(&self) -> Option<String> {
            None
        }

        fn supports_goose(&self) -> bool {
            true
        }
    }

    #[test]
    fn project_prompt_text_uses_the_source_display_name() {
        let prompt = crate::roam::runtime().block_on(project_prompt_text(
            &ProjectEndpoint,
            "alpha",
            "Be precise.",
        ));
        assert!(prompt.starts_with("# Grouse project chat: Alpha Project\n\nProject ID: alpha\n\nBe precise."));
        assert!(prompt.contains("grouse-tools__project_memory_read"));
        assert!(prompt.contains("projectId: \"alpha\""));
    }

    struct TagEndpoint {
        ignore_filters: bool,
    }

    impl ChatEndpoint for TagEndpoint {
        fn request(
            &self,
            method: &str,
            params: Value,
        ) -> futures::future::BoxFuture<'static, Result<Value, AcpError>> {
            let ignore_filters = self.ignore_filters;
            let method = method.to_string();
            Box::pin(async move {
                match method.as_str() {
                    "_goose/unstable/sources/list" => Ok(json!({
                        "sources": [
                            {"name": "alpha", "path": "projects/alpha.md"},
                            {"name": "beta", "path": "projects/beta.md"}
                        ]
                    })),
                    "session/list" => {
                        let project = params
                            .pointer("/_meta/tags/grouse.project")
                            .and_then(Value::as_str);
                        let all = vec![
                            json!({"sessionId": "s1", "_meta": {"projectId": "beta"}}),
                            json!({"sessionId": "s2", "_meta": {}}),
                            json!({"sessionId": "s3", "_meta": {}}),
                        ];
                        let rows = if ignore_filters || project.is_none() {
                            all
                        } else if project == Some("alpha") {
                            vec![json!({"sessionId": "s2", "_meta": {}})]
                        } else {
                            Vec::new()
                        };
                        Ok(json!({"sessions": rows}))
                    }
                    _ => Err(AcpError::internal_error().data("unexpected method")),
                }
            })
        }

        fn notify(&self, _method: &str, _params: Value) -> Result<(), AcpError> {
            Ok(())
        }

        fn wire_id(&self, display: &str) -> String {
            display.to_string()
        }

        fn accepts_prompt(&self) -> bool {
            true
        }

        fn label(&self) -> Option<String> {
            None
        }

        fn supports_goose(&self) -> bool {
            true
        }

        fn server_capabilities(&self) -> Option<ServerCapabilities> {
            Some(ServerCapabilities {
                goose_support: Some(true),
                session_list: true,
                tags_supported: Some(true),
                tag_probe_attempted: true,
                ..Default::default()
            })
        }
    }

    #[test]
    fn project_claims_use_filtered_rows_and_reject_ignored_filters() {
        let endpoint = TagEndpoint { ignore_filters: false };
        let all = std::collections::HashSet::from([
            "s1".to_string(),
            "s2".to_string(),
            "s3".to_string(),
        ]);
        let claims = crate::roam::runtime().block_on(project_tag_claims(&endpoint, &all));
        assert_eq!(
            claims.get("alpha"),
            Some(&std::collections::HashSet::from(["s2".to_string()]))
        );
        assert_eq!(
            claims.get("beta"),
            Some(&std::collections::HashSet::new())
        );
        let members = crate::roam::runtime()
            .block_on(project_session_ids(&endpoint, "alpha"))
            .unwrap();
        assert_eq!(members, std::collections::HashSet::from(["s2".to_string()]));

        let ignored = TagEndpoint { ignore_filters: true };
        assert!(crate::roam::runtime()
            .block_on(project_tag_claims(&ignored, &all))
            .is_empty());
        assert!(crate::roam::runtime()
            .block_on(project_session_ids(&ignored, "alpha"))
            .is_none());
    }
}

