// SPDX-License-Identifier: AGPL-3.0-or-later

//! grouse-core: the stable ACP client for Grouse, built on the official
//! `agent-client-protocol` SDK.
//!
//! This is the durable surface every native UI consumes through a uniffi
//! interface. The core owns the connection, session list, active transcript,
//! caches, reconnect/backoff, and remote-change resync. UIs render state and
//! send intents; they never reimplement client logic.
//!
//! Architecture (see INTERNAL.md for the pinned seams): the uniffi surface
//! lives here — the records/enums, the `CoreListener`/`GrouseUnstableListener`
//! callback interfaces, the `Core` object (intents, status machine, reconnect
//! orchestration, remote-change resync, roam routing) — while the network
//! lives in [`spine`] (the live connection + handshake + notification
//! dispatch), [`roam`] (parallel peers), [`transcript`]/[`cache`] (the
//! stores), and [`unstable`] (the goose-fork shim). All network I/O, reply
//! dispatch, and `CoreListener` callbacks run on the core's single tokio
//! runtime ([`roam::runtime`]); the intents enqueue onto it and return.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::cache::{CacheStore, ProjectAssignment};
use crate::roam::{active_peer, RoamPeer};
use crate::spine::ConnectSpec;
use crate::transcript::TranscriptStore;

uniffi::setup_scaffolding!();

mod advisor;
mod attachments;
pub mod cards;
#[cfg(target_os = "android")]
mod android_context;
mod connection;
mod followed_run;
mod grouse_tools;
mod hidden;
mod my_day;
#[cfg(test)]
mod my_day_tests;
mod paging;
mod roam_intents;

// The file-ingest types are part of the PUBLIC surface — they are fields of
// `Item`, listener payloads and (for a shared file) the fetch key — so they are
// re-exported rather than left inside the module that happens to implement them.
pub use attachments::{FileEvent, SharedFile, UploadedFile};
pub mod cache;
pub mod capi;
pub mod imgrescale;
pub mod notify;
pub mod roam;
mod session;
use session::CacheInvalidationClaim;
pub mod speak;
pub mod spine;
/// The client-visible surface as data — the parity ratchet's inventory
/// (`docs/PARITY.md`). Not protocol: it changes nothing at runtime.
pub mod surface;
mod summarize;
mod tasks;
pub mod transcript;
pub mod transport;
pub mod unstable;
mod version;

pub use transport::WsTransport;
pub use unstable::GrouseUnstable;

// ---------------------------------------------------------------------------
// Records & enums (CONTRACT §2, §3.4, §5)
// ---------------------------------------------------------------------------

/// Connection and configuration for a goosed ACP server (CONTRACT §2).
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ServerConfig {
    /// Hostname or IP, no scheme.
    pub host: String,
    pub port: u16,
    /// `X-Secret-Key` header value.
    pub secret_key: String,
    /// `true` -> `wss://`, `false` -> `ws://`.
    pub use_tls: bool,
    /// `true` -> accept any server certificate (historical trust-all). When
    /// `false` (the default) the transport verifies the chain and hostname
    /// against WebPKI roots plus any `ca_cert_pem`. Set on a self-signed host.
    pub accept_invalid_certs: bool,
    /// PEM-encoded CA certificate(s) added to the verifier's trust store when
    /// verifying (ignored when `accept_invalid_certs` is `true`).
    pub ca_cert_pem: Option<String>,
    /// Absolute working directory; must exist in the goose container.
    pub cwd: String,
    pub auto_connect: bool,
    /// `_meta.client`, e.g. "grouse-desktop" | "grouse" | "grouse-cli".
    pub client_id: String,
    /// Start the fresh session as a recipe session (`session/new` recipeId),
    /// for recipe runs on a cold start (gap 4: no connect happened yet).
    pub initial_recipe_id: Option<String>,
    /// Start the fresh session under this Grouse project on a cold start.
    /// The association is emitted only as a proven `grouse.project` tag;
    /// legacy Goose `projectId` is never used.
    #[serde(default)]
    pub initial_project_id: Option<String>,
}

/// Connection lifecycle (CONTRACT §3.3).
#[derive(uniffi::Enum, Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub enum ConnectionStatus {
    #[default]
    Disconnected,
    Connecting,
    Ready,
    Syncing,
    Error {
        message: String,
    },
    /// An advisory one-off failure on a control path (e.g. a failed
    /// `session/set_config_option`): the connection is FINE — the receiving
    /// client should surface the message as text only, never flip its online
    /// state (clients treat `Error` as "the wire is down").
    Alert {
        message: String,
    },
}

/// A session list entry (CONTRACT §3.2/§3.3).
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    /// Server timestamp; the core compares it against its transcript cache.
    pub updated_at: String,
    pub last_message_snippet: Option<String>,
    /// The session's Grouse project, learned from fresh `grouse.project`
    /// filtered-list claims (absent for unfiled sessions).
    pub project_id: Option<String>,
    /// From the reply's `_meta.messageCount`.
    pub message_count: i64,
    /// From the reply's `_meta.model`.
    pub model: String,
    /// From the reply's `_meta.hasRecipe`.
    pub has_recipe: bool,
    /// True while the session has backgrounded content the UI has not shown
    /// yet — the green-dot indicator (hub staging, for any transport).
    pub has_new: bool,
    /// The session's mode (`grouse.mode`: `chat` / `dev`, or `unknown` when the
    /// endpoint has not proved tag filtering or a complete mode walk). A row's
    /// own tag is used when present; otherwise proven filtered lists supply the
    /// mode. Unknown is never silently promoted to chat or dev.
    pub mode: Option<String>,
    /// True when the session is archived (goose stamps `_meta.archivedAt` and
    /// `session/list` has no archived filter — the flag lets UIs list and
    /// restore archived chats instead of dropping them). Always false for
    /// roam peer sessions.
    pub archived: bool,
    /// True when this row came from the on-disk directory cache rather than a
    /// fresh `session/list` answer. Clients must render it as a paint cache,
    /// never as confirmation that the server currently lists the session.
    #[serde(default)]
    pub cached: bool,
}

/// Which connection owns a display session id (§3 of the 2026-11-22 audit).
///
/// Clients used to re-derive this from the `roam:<peer>:<id>` prefix in three
/// different languages. The core already resolves the owner for routing; this
/// record is that answer, exposed as data: `kind` is `"main"` or `"roam"`, and
/// `label` is the peer's connection-card label (empty for the main wire).
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionOwner {
    pub kind: String,
    pub label: String,
}

/// A standard ACP `elicitation/create` request, independent of the Goose
/// unstable shim. `schema` is the requested JSON schema; `request_id` is the
/// opaque key to pass back to [`Core::respond_elicitation`].
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ElicitationRequest {
    pub request_id: String,
    pub schema: String,
    /// Display session id (`roam:<label>:<id>` for a peer), or empty when the
    /// server did not scope the form to a session.
    pub session_id: String,
    pub owner: SessionOwner,
}

/// A read-only snapshot of the capabilities one endpoint negotiated at
/// `initialize`. Clients use it to degrade the UI per endpoint: hide Goose-only
/// controls (`goose_support`) and history/list/delete controls when the
/// standard ACP capabilities are absent (`session_list`, `load_session`,
/// `session_delete`). Populated on Ready/session open; empty (all `false`,
/// `protocol_version` 0) before the first handshake.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EndpointCapabilities {
    /// The endpoint speaks the Goose unstable extension methods.
    pub goose_support: bool,
    /// ACP `session/list` is advertised.
    pub session_list: bool,
    /// ACP `session/load` is advertised.
    pub load_session: bool,
    /// ACP `session/delete` is advertised.
    pub session_delete: bool,
    /// The negotiated ACP protocol version (0 when unknown).
    pub protocol_version: u16,
    /// The agent's advertised name, if any.
    pub agent_name: Option<String>,
    /// The agent's advertised version, if any.
    pub agent_version: Option<String>,
}

/// Roam labels name a namespace inside `roam:<label>:<id>`. A label containing
/// `:` swallows the separator and lets two peers address the same display id
/// (`home` + `home:nas` + raw id `nas:s1` both produce `roam:home:nas:s1`), so
/// reject it before anything is dialled or stored. Blank/padded labels are
/// rejected too: they cannot be matched reliably by later intents.
fn check_roam_label(label: &str) -> Result<(), String> {
    if label.trim().is_empty() {
        return Err("roam label must not be empty or whitespace".to_string());
    }
    if label.trim() != label {
        return Err(format!(
            "roam label {label:?} must not have leading or trailing whitespace"
        ));
    }
    if label.contains(':') {
        // A label that looks like `roam:...` is covered by this too: it would
        // put a second namespace prefix inside the display id.
        return Err(format!(
            "roam label {label:?} contains ':' — display ids are `roam:<label>:<id>`, so ':' makes the owner ambiguous"
        ));
    }
    Ok(())
}

/// Classify a display id against the labels of the peers that are KNOWN now,
/// without touching the registry (so the rule is testable in isolation).
///
/// The longest matching known label wins — the same resolution `owner_for`
/// uses, including the legacy case of a nested label that predates
/// [`check_roam_label`]. A `roam:` id for which no peer matches is STILL roam:
/// with no legal ':' in labels, the first component is the namespace and the
/// remainder is a wire id that may itself contain ':'.
fn classify_session_owner(session_id: &str, known_labels: &[String]) -> SessionOwner {
    let Some(rest) = session_id.strip_prefix(crate::session::ROAM_PREFIX) else {
        return SessionOwner {
            kind: "main".to_string(),
            label: String::new(),
        };
    };
    let matched = known_labels
        .iter()
        .filter(|label| {
            rest == label.as_str()
                || (rest.len() > label.len()
                    && rest.starts_with(label.as_str())
                    && rest.as_bytes()[label.len()] == b':')
        })
        .max_by_key(|label| label.len());
    let label = match matched {
        Some(label) => label.to_string(),
        None => rest.split_once(':').map_or(rest, |(label, _)| label).to_string(),
    };
    SessionOwner {
        kind: "roam".to_string(),
        label,
    }
}

/// One accumulated transcript bubble (CONTRACT §3.3/§4.3).
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Message {
    /// Bubble key (`message_id`); empty for live bubbles without an id.
    pub id: String,
    /// `user` | `agent` | `thought` | `tool` | `error`.
    pub role: String,
    /// Bubble text. For `tool` this is the TITLE ONLY (serve shape); the
    /// tool's output lives in [`Message::output`], delivered separately so a
    /// chip never renders the result in its header.
    pub content: String,
    /// Tool-role only: the tool's output/result text (live chunks appended,
    /// completion replaces). Empty for other roles and for serve's transcript
    /// projection (serve streams output separately, §4).
    pub output: String,
}

/// The kind of a rich transcript [`Item`] (docs/TRANSCRIPT_MODEL.md). One
/// variant per thing a client draws, so a chart stays a chart and an MCP app
/// keeps its identity through replay and restart.
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemKind {
    User,
    Agent,
    Thought,
    Tool,
    ToolGroup,
    Chart,
    McpApp,
    /// A file the SERVER shared (`grouse-tools__attachment_share`). Carries the
    /// reference in `files` and never the bytes — the client fetches them with
    /// `Core::fetch_file`, so the transcript, the session store and every replay
    /// stay small (see `attachments::SharedFile`).
    File,
    Error,
    /// One note from the dev-chat advisor (docs/ADVISOR.md): a text row that wears a severity
    /// badge (`Item::detail`). It is an ordinary row in the stream — the same path a thought or
    /// a tool call takes — and it is NOT transcript in the sense that matters: the server never
    /// stores it, so a replay does not resurrect it.
    Advisor,
}

/// One tool call inside a [`ItemKind::ToolGroup`] item.
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub title: String,
    /// The tool's input/arguments (desktop "detail").
    pub detail: String,
    pub output: String,
    pub status: String,
    /// The thinking that immediately preceded THIS call, absorbed from the
    /// `Thought` rows above it (issue #13). Per call, not per run, so an expanded
    /// run shows the loop in order: think, call, think, call.
    #[serde(default)]
    pub thought: String,
    /// This call's own position (see `Item::seq`). A grouped run is ONE bubble
    /// but N client rows, so every call needs a distinct position; reusing the
    /// group's anchor would sort them all to the same place.
    #[serde(default)]
    pub seq: u32,
    /// A delegate call's subagent activity (see [`SubagentStep`]); empty for an
    /// ordinary call. Rides the call, not the group, so a delegate inside a
    /// collapsed run still shows its child's work.
    #[serde(default)]
    pub steps: Vec<SubagentStep>,
}

/// A rich transcript item — the unit the new clients render
/// (docs/TRANSCRIPT_MODEL.md). Self-describing and round-trips through the
/// cache, so an MCP app or chart restores with full fidelity.
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    /// Stable key: the server `message_id` for text, the `tool_call_id` for
    /// tool-ish rows, or a core-assigned `@n` for a text row the server sent
    /// without an id.
    pub id: String,
    pub kind: ItemKind,
    /// Body text; the tool/app/chart TITLE for tool-ish rows.
    pub text: String,
    /// Tool input, chart spec, or MCP-app input.
    pub detail: String,
    /// Tool result.
    pub output: String,
    /// Tool lifecycle (`in_progress` / `completed` / `failed`).
    pub status: String,
    /// `ItemKind::McpApp` only: `<extension>|<uri>`, the resource-read key.
    pub app_key: String,
    /// `ItemKind::ToolGroup` only: the collapsed calls.
    pub calls: Vec<ToolCall>,
    /// `ItemKind::ToolGroup` / `Tool` only: the model's own framing of the step —
    /// the thinking that preceded the run, absorbed so a 20-call loop reads as a
    /// few meaningful rows instead of a wall of chips. Shown when the chip opens.
    #[serde(default)]
    pub thought: String,
    /// `ItemKind::ToolGroup` / `Tool` only: a one-line label for the step. The
    /// core fills it from the run's thinking; empty means the client falls back
    /// to the call titles.
    #[serde(default)]
    pub summary: String,
    /// `ItemKind::Tool` only: the child tool calls a SUBAGENT made under this
    /// delegate row, oldest first (bounded). Empty for ordinary calls. A
    /// grouped run carries them per `ToolCall` instead.
    #[serde(default)]
    pub steps: Vec<SubagentStep>,
    /// `ItemKind::User` only: how many attachments (images / resources) rode
    /// this prompt. The store owns the ROW — identity, position, one row per
    /// prompt — while the client owns the pixels, matching them to this row by
    /// text. Without it a client that kept its own attachment bubble produced a
    /// second row for the same prompt, with a position from a different counter.
    #[serde(default)]
    pub attachments: u32,
    /// `ItemKind::User` only: the files that rode this prompt, BY NAME.
    ///
    /// `attachments` is a count over images and files together, so a prompt
    /// whose file was silently dropped looked identical to one that worked.
    /// This is the row's own record of what it carried: name, mime, bytes, the
    /// server-side path and the sha256 that path is derived from.
    ///
    /// A row echoed locally carries these from send time. A row REPLAYED from
    /// the server has only what goose stored — the rendered prompt — so the
    /// record is RECOVERED from goose's own link stub
    /// (`attachments::split_links`): the name comes back exactly, the MIME is
    /// derived from the name, and `bytes` is 0 because the stub carries no size
    /// (a UI shows a kind without a size rather than a made-up one). A text file
    /// is inlined by goose instead of stubbed, so a replayed one has no record
    /// at all — it displays as its contents, which is what it was.
    ///
    /// `ItemKind::File` rows carry the file the SERVER shared here too — same
    /// five fields, opposite direction. The item is a reference: `path` is the
    /// server-side key a client hands to `Core::fetch_file`, and `sha256` is what
    /// makes a second fetch free.
    #[serde(default)]
    pub files: Vec<crate::attachments::UploadedFile>,
    /// Images the row carries, as `data:<mime>;base64,<data>` URIs the client
    /// renders directly: the pixels goose REPLAYS (a prompt echo re-delivered
    /// by `session/load`) as `ContentBlock::Image` chunks. The core flattening
    /// these to the text "[image]" is what made every echoed image vanish into
    /// that placeholder on the next reload. A prompt we echoed locally carries
    /// them from send time; a replayed row accumulates them from its chunks.
    #[serde(default)]
    pub images: Vec<String>,
    /// Text rows only: the SERVER's own id for this message (`message_id`),
    /// empty when it sent none.
    ///
    /// `id` cannot carry it: that is the client's stable key (a core-assigned
    /// `@n` for a locally echoed prompt), and overloading the two meant a
    /// cached user row had no server identity at all. A replay could then only
    /// recognise the prompt it was re-delivering by comparing TEXT, and when
    /// that match failed the same question landed twice — the copy at the bottom
    /// of a reopened chat. Identity is what anchors a merge; never text.
    #[serde(default)]
    pub message_id: String,
    /// Position in the transcript, ascending. Clients MUST insert by this rather
    /// than by arrival: an item can be (re)delivered late — a prompt echo after
    /// the reply it prompted, or a page of older rows drained back in — and
    /// appending it on arrival put the question below its own answer.
    #[serde(default)]
    pub seq: u32,
    /// Text rows only: when the SERVER says the message was created (epoch seconds,
    /// from `_meta.goose.created`; `0` when it sent no stamp — a tool row, or a
    /// prompt echoed locally whose own chunk never came back).
    ///
    /// `seq` only orders rows inside one chat. This is the clock that lets a chat row
    /// share an axis with things that never came through the transcript — a My Day
    /// card, a snooze someone took in another app — which is what an area timeline is
    /// built from. goose has always sent it; the core simply never read it.
    #[serde(default)]
    pub created: i64,
    /// `ItemKind::Agent` only: the card this message carries (docs/CARDS.md), as
    /// compact JSON, or empty. When set, `text` is the message with the card block
    /// removed. A card names issues by id; it never carries an action.
    #[serde(default)]
    pub card: String,
}

/// The fetch behind [`Core::thread_timeline`].
///
/// A free function, not an `async fn` on the `#[uniffi::export]` impl block: uniffi exports
/// those as `suspend` functions, which pulled kotlinx-coroutines into the generated Android
/// bindings for a call no client makes directly (the answer arrives on the listener).
async fn load_thread_timeline(core: &Core, label: String) {
    let raw = core
        .tasks_call(|wire| crate::tasks::timeline_params(wire, &label, 400))
        .await;
    let events = raw
        .as_deref()
        .ok()
        .map(crate::tasks::timeline_events)
        .unwrap_or_default();
    let rows = crate::tasks::merge_timeline(events, core.timeline_chat());
    core.inner.listener.on_thread_timeline(label, rows);
}

/// One lane of BACKGROUND work in the active chat: a delegate/sub-agent run (CONTRACT
/// §3.7). An ordinary tool call is a step of the turn, not a lane, however long it runs.
///
/// goose keeps sub-agent SESSIONS out of ACP, so the only place their work appears is
/// the parent's delegate row (`SubagentStep`s, parsed from `subagent:<id>`
/// notifications). This is a getter over the transcript the core already holds —
/// no network, no extra state — so it answers for a roam chat, a replayed chat and a
/// cached one alike.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActiveWork {
    /// The tool call this lane belongs to (its `tool_call_id`).
    pub id: String,
    /// The step's label as the transcript shows it (the run summary, else the call title).
    pub title: String,
    /// The call's arguments / brief, trimmed to one line.
    pub detail: String,
    /// `in_progress` | `completed` | `failed` — the call's lifecycle as the transcript
    /// recorded it.
    pub status: String,
    /// Whether this lane is RUNNING NOW: `status == "in_progress"` **and** the chat still
    /// holds a turn. The second half is what makes the count honest — a tool call whose
    /// response never came (a stopped turn, a dropped wire) keeps `in_progress` in the
    /// stored history forever, and this session had 27 of them, which is how the badge
    /// came to claim "26 running" in an idle chat (2026-11-08).
    pub running: bool,
    /// `running` | `completed` | `failed` | `cancelled` | `unfinished` — the lane's outcome
    /// as a client should print it. `status` above is the TOOL CALL's; for a delegate that
    /// is only ever "completed" (the ack), so a viewer that printed it said "done" while the
    /// child was working. `cancelled` is set when the turn that delegated it was stopped —
    /// stopping a turn kills its subagents, because goose runs them inside it.
    pub outcome: String,
    /// Whether goose reported a SUB-AGENT working under this call (any `SubagentStep`).
    /// A delegate that has not called a tool yet reads `false` and shows up as running
    /// work instead, which is the honest answer: nothing has come back to say otherwise.
    pub subagent: bool,
    /// The child tool calls the sub-agent made, oldest first (bounded by the store).
    pub steps: Vec<SubagentStep>,
}

/// One row of an AREA TIMELINE: the conversation of a thread's own chat interleaved
/// with the My Day cards for that area and the actions taken on them (CONTRACT §3.8).
///
/// The merge happens in the core — see `tasks::merge_timeline` — because the two sources
/// have different shapes and two renderers that each merged them would disagree about
/// ties and about unstamped rows, which is the kind of disagreement that reads as a bug.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineRow {
    /// Epoch seconds. `0` = the source gave no instant (an unstamped chat row), and such
    /// a row sorts LAST: unknown is not 1970.
    pub at: i64,
    /// `item` (a card) | `action` (something done to one) | `attention` (something a
    /// scheduled run actually said about it) | `chat` (a message in this area's chat).
    pub kind: String,
    /// The item id for a card/action/attention row, the transcript item id for chat.
    pub id: String,
    /// Chat only: `user` | `agent`.
    pub role: String,
    /// The line to show: a card's title, an action's sentence, or the message.
    pub text: String,
    /// A card's detail — what the title assumes the reader already knows.
    pub detail: String,
    /// A card's own state (`open`/`snoozed`/`done`), or an action's kind
    /// (`observation`/`decision`/`reaction`/`resolution`).
    pub state: String,
    /// A card's kind (`commitment`, `waiting`, `obligation`, …).
    pub item_kind: String,
    /// ISO instant when the card is due, or empty.
    pub due_at: String,
    /// The card this action belongs to, for an action row.
    pub item_title: String,
}

/// One tool call a SUBAGENT made on behalf of a delegate call.
///
/// goose does not expose subagent sessions over ACP (`ACP_VISIBLE_SESSION_TYPES`
/// excludes them), but it forwards each child tool request into the parent's
/// delegate row as `_meta.toolNotification` with a `subagent:<id>` logger. That
/// stream is the record of what the delegate actually did, so the row carries it.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubagentStep {
    /// The tool the subagent called (`developer__shell`, `read_file`, …).
    pub name: String,
    /// One line of its arguments (command, path, query), already trimmed.
    pub detail: String,
}

/// One piece of advice from the dev-session advisor (docs/ADVISOR.md).
///
/// Emitted as a LIST, because a review is several notes and the severity is per note: the
/// reader acts on the `[blocker]` first. The batch reaches the clients as this event and the
/// human as a row per note (`ItemKind::Advisor`); the agent is given the same notes as one
/// follow-up turn it answers (`Core::maybe_follow_up`).
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AdvisorNote {
    /// `blocker`, `concern` or `nit`, in the advisor's own vocabulary (Oh My Pi's, which the
    /// review parses from the note's tag). Clients colour by it and sort by it; an unknown value
    /// is treated as `concern` rather than trusted to be the mild one.
    pub severity: String,
    /// One line of advice, already stripped of its tag and de-duplicated by the core.
    pub text: String,
}

/// One transcript mutation carried by `CoreListener::on_item`
/// (docs/TRANSCRIPT_MODEL.md). The single stream: `Upsert` is authoritative and
/// idempotent, the `Append*` ops are O(chunk) streaming shortcuts.
#[derive(uniffi::Enum, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
// `Item` is the payload by design (the stream's system of record); boxing it
// would change the generated uniffi shape and add an allocation per update.
#[allow(clippy::large_enum_variant)]
pub enum TranscriptOp {
    /// The window is being replaced wholesale (session switch, cache paint, or
    /// a replay that could not merge). Clients clear their item store.
    Reset { session_id: String },
    /// Insert or replace by id (system of record).
    Upsert { item: Item },
    /// Live text delta appended to an existing item.
    AppendText { id: String, chunk: String },
    /// Live tool-output delta appended to an existing item.
    AppendOutput { id: String, chunk: String },
    /// Drop an item by id.
    Remove { id: String },
    /// The pagination cursor: the oldest item the client holds, and whether the
    /// core can still produce older items (`load_older`).
    /// `cached` is true when the rows on screen were painted from the on-disk
    /// cache and no authoritative replay or live chunk has settled them yet —
    /// the client can show a "cached/stale" indicator until it clears.
    Window { oldest_id: String, has_older: bool, cached: bool },
}

/// The core's window over the active session's transcript
/// (docs/TRANSCRIPT_MODEL.md). `oldest_id` is empty when the window is empty.
#[derive(
    uniffi::Record, Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize,
)]
pub struct TranscriptWindow {
    pub oldest_id: String,
    pub newest_id: String,
    pub has_older: bool,
    /// True when the rows on screen were painted from the on-disk cache and no
    /// authoritative replay or live chunk has settled them yet. The client can
    /// show a "cached/stale" indicator until this clears.
    pub cached: bool,
}

/// How hard a session reload works (grouse#18).
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RefreshMode {
    /// Catch up with what is already known: a settled-and-current cache
    /// suppresses the replay, a settled-but-stale one merges a bounded tail, and
    /// an incomplete store (a turn in flight, or a wire that dropped mid-turn)
    /// still takes the full replay — silently, ending in one windowed paint.
    /// This is the everyday "this chat looks stale" refresh.
    Quick,
    /// Ignore freshness and replay the whole session: the escape hatch for a
    /// view known to have drifted.
    Full,
}

/// Collapses the desktop's toolgroup/chart/mcpapp split (CONTRACT §3.4).
#[derive(uniffi::Enum, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ToolCallKind {
    Plain,
    Chart {
        spec: String,
    },
    McpApp {
        app_key: String,
        uri: String,
        extension: String,
        input: String,
    },
}

fn unknown_config_option_kind() -> String {
    "unknown".to_string()
}

/// A session config entry reported by ACP (provider/model/mode/thinking_effort
/// are the common goose options, but servers may expose others).
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConfigOption {
    pub id: String,
    pub value: String,
    /// Human-readable label (the SDK's SessionConfigOption.name).
    pub name: String,
    /// ACP option kind: `select`, `boolean`, or `unknown` when the server did
    /// not provide enough information to identify one. An empty choice list
    /// alone never makes an option boolean.
    #[serde(default = "unknown_config_option_kind")]
    pub kind: String,
    /// Selectable choices for dropdowns, from the reply's `choices` array
    /// ({value, name}); empty when the server doesn't send them (the
    /// config_option_update notification path has no choices in the schema).
    pub choices: Vec<ConfigChoice>,
}

/// One selectable config choice ({value, name} from the raw reply).
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
}

/// One slash command a client can offer right now (ACP `AvailableCommand`).
///
/// Carries the description and the input hint, not just a name: recipe slash
/// commands are otherwise indistinguishable from goose's built-ins in the
/// composer's autocomplete.
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SlashCommand {
    /// Command name as advertised (the composer prepends the `/`).
    pub name: String,
    /// Human-readable description, when the server (or a local command) has one.
    pub description: String,
    /// Placeholder for free text typed after the command name; empty when the
    /// command takes none.
    pub hint: String,

}

/// One file or image in a chat's artifacts shelf (gh#123).
///
/// Derived from the transcript: every `Item::files` entry (user uploads and
/// server-shared files) and every image carried by a row. The list is a view
/// over what the transcript already holds — no extra storage and no goose
/// change; `sha256`/`path` are the same keys `fetch_file` takes.
#[derive(uniffi::Record, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Artifact {
    pub name: String,
    pub mime: String,
    pub bytes: u64,
    /// Server-side path for a shared file (the key `fetch_file` takes); empty
    /// for images and for locally echoed uploads.
    pub path: String,
    /// Content digest when known; the key that dedupes a repeated file.
    pub sha256: String,
    /// `"file"` or `"image"`.
    pub kind: String,
    /// The transcript row that carries it (what "show in chat" scrolls to).
    pub item_id: String,
    pub seq: u32,
    /// `data:` URI for an image (empty for files).
    pub preview: String,
}

/// Build the artifacts shelf from a transcript's rich items, in transcript
/// order: files first per row, then its images. A file repeated on another row
/// is one shelf entry (deduped by digest, or by item+name when there is none);
/// an identical image is listed once.
pub(crate) fn artifacts_from_items(items: &[Item]) -> Vec<Artifact> {
    let mut out = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for item in items {
        for (i, file) in item.files.iter().enumerate() {
            let key = if !file.sha256.is_empty() {
                format!("sha:{}", file.sha256)
            } else {
                format!("item:{}:{}:{}", item.id, file.name, i)
            };
            if !seen.insert(key) {
                continue;
            }
            out.push(Artifact {
                name: file.name.clone(),
                mime: file.mime.clone(),
                bytes: file.bytes,
                path: file.path.clone(),
                sha256: file.sha256.clone(),
                kind: "file".to_string(),
                item_id: item.id.clone(),
                seq: item.seq,
                preview: String::new(),
            });
        }
        for uri in &item.images {
            if !seen.insert(format!("img:{uri}")) {
                continue;
            }
            let mime = uri
                .strip_prefix("data:")
                .and_then(|rest| rest.split(';').next())
                .filter(|m| !m.is_empty())
                .unwrap_or("image/*")
                .to_string();
            let ext = match mime.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => "img",
            };
            let bytes = (uri.len() as u64) * 3 / 4;
            out.push(Artifact {
                name: format!("image-{}.{}", item.seq, ext),
                mime,
                bytes,
                path: String::new(),
                sha256: String::new(),
                kind: "image".to_string(),
                item_id: item.id.clone(),
                seq: item.seq,
                preview: uri.clone(),
            });
        }
    }
    out
}

/// The `(provider, model)` a config-option list reports, when it names either.
///
/// Options with an empty value are ignored: a partial update that carries only
/// `mode` must not erase the provider/model the chat already reported.
pub(crate) fn model_from_config(
    options: &[ConfigOption],
) -> Option<(Option<String>, Option<String>)> {
    let pick = |id: &str| {
        options
            .iter()
            .find(|option| option.id == id)
            .map(|option| option.value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let provider = pick("provider");
    let model = pick("model");
    if provider.is_none() && model.is_none() {
        None
    } else {
        Some((provider, model))
    }
}

/// The slash commands a client should offer: what the server last announced,
/// plus Grouse-local commands that never reach goose. `/advisor` is offered
/// whenever the advisor switch is on — the core intercepts it (see
/// `hidden::is_advisor_command`) and runs a review of the last completed turn.
pub(crate) fn merged_commands(state: &CoreState, features: bool) -> Vec<SlashCommand> {
    let mut commands = state.server_commands.clone();
    let has_advisor = commands
        .iter()
        .any(|c| c.name.trim_start_matches('/').eq_ignore_ascii_case("advisor"));
    if features && state.advisor && !has_advisor {
        commands.push(SlashCommand {
            name: "advisor".to_string(),
            description: "review the last turn with the advisor".to_string(),
            hint: String::new(),
        });
    }
    commands
}

/// One permission option (CONTRACT §5 / inventory §3).
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// A server permission request surfaced to the UI (CONTRACT §3.2/§5).
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PermissionRequest {
    pub tool_call_id: String,
    pub title: String,
    pub detail: String,
    pub options: Vec<PermissionOption>,
    /// The DISPLAY session id this approval belongs to (`roam:<label>:<id>`
    /// for a peer chat), not a bare wire id the client has to re-prefix.
    pub session_id: String,
    /// Which wire asked: `"main"` or a roam peer's bare connection-card label.
    /// `respond_permission` still routes by `tool_call_id`, but the prompt must
    /// be able to name the chat/wire instead of guessing from the screen.
    pub owner: String,
}

impl PermissionRequest {
    /// Stamp the chat and wire that raised this prompt. Call this at the wire
    /// construction site (main spine and roam peer), where the real owner is
    /// known; [`crate::session::DispatchHost::permission`] fills anything a
    /// caller leaves empty from the display id.
    ///
    /// `session_id` is the DISPLAY id; `owner` is `"main"` for the main wire or
    /// the peer's bare label for roam (never `roam:<label>`, which the client
    /// would have to parse back out).
    pub(crate) fn on_chat(mut self, session_id: &str, owner: &str) -> Self {
        self.session_id = session_id.to_string();
        self.owner = owner.to_string();
        self
    }
}

/// The UI's answer to a permission request (CONTRACT §5).
#[derive(uniffi::Enum, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PermissionOutcome {
    Selected { option_id: String },
    Cancelled,
}

/// A project/skill summary from `sources/list` (CONTRACT §5).
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProjectSummary {
    pub path: String,
    pub name: String,
    pub description: Option<String>,
}

/// A prompt to send (CONTRACT §3.1). One or more content blocks.
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Prompt {
    pub blocks: Vec<PromptBlock>,
}

/// A prompt content block: text / image / resource (CONTRACT §3.4).
#[derive(uniffi::Enum, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PromptBlock {
    Text {
        text: String,
    },
    /// `data` is base64; `mime_type` e.g. `image/png`.
    Image {
        mime_type: String,
        data: String,
    },
    /// `text` and `blob` are mutually exclusive; `blob` is base64.
    ///
    /// NOTE: goose DROPS this block when it carries a `blob` (no `else` in
    /// `convert_acp_prompt_to_message`). Upload through the attachments
    /// extension and send [`PromptBlock::Link`] instead -- see
    /// `attachments.rs`.
    Resource {
        uri: String,
        mime_type: String,
        text: Option<String>,
        blob: Option<String>,
    },
    /// A `resource_link`: a URI the SERVER resolves.
    ///
    /// A `file://` URI pointing at something on goose's own disk is inlined by
    /// the server when the file is text, and handed over as an opaque path stub
    /// when it is not. That asymmetry is the feature: a text file arrives as
    /// its contents with no bytes on the wire, and a PDF arrives as a path the
    /// agent can act on with its own tools.
    Link {
        uri: String,
        name: String,
        mime_type: String,
    },
}

/// The session the UI believes is active when sending a prompt (CONTRACT §3.1).
///
/// A mismatch means the UI is showing a different chat than the socket is bound
/// to; the core rejects the send instead of mis-routing it.
#[derive(uniffi::Record, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SendExpect {
    pub session_id: String,
}

// ---------------------------------------------------------------------------
// Callback interfaces (core -> UI)
// ---------------------------------------------------------------------------

/// Stable events, one method per family (CONTRACT §3.2).
#[uniffi::export(callback_interface)]
pub trait CoreListener: Send + Sync {
    fn on_status(&self, status: ConnectionStatus);
    fn on_sessions(&self, sessions: Vec<SessionSummary>);
    /// The item stream (docs/TRANSCRIPT_MODEL.md): every transcript row.
    fn on_item(&self, op: TranscriptOp);
    /// Context-window usage + cost (`used`/`size` in tokens).
    fn on_usage(&self, used: i64, size: i64, cost: f64, currency: String);
    /// A turn finished (`stop_reason` is the server's).
    fn on_run_ended(&self, session_id: String, stop_reason: String);

    /// An area's timeline arrived: the thread chat's conversation merged with its My Day
    /// cards and the actions taken on them, oldest first (CONTRACT §3.8). Quiet on
    /// failure by design — like the context report, a timeline that cannot be read must
    /// not take the chat down with it; the rows simply keep what they had.
    ///
    /// Required, not defaulted: uniffi refuses a default body on an exported trait, so
    /// every listener states what it does with the rows (a client that has no timeline
    /// surface accepts and drops them).
    fn on_thread_timeline(&self, label: String, rows: Vec<TimelineRow>);

    /// The surfacing-sensitivity readout, as the server's own JSON: the current level, and
    /// what each level would do on today's board (see `state_sensitivity_preview`). A
    /// string rather than a record because it is a SETTING's answer, not transcript state,
    /// and the shape can gain a number without moving the ABI. Quiet on failure: a knob
    /// that cannot be read must not take the board down with it.
    fn on_sensitivity(&self, data: String);
    /// A sanitized, sentence-sized chunk of the assistant's visible text, ready
    /// for a client's TTS engine (see `docs/TRANSCRIPT_MODEL.md`). Emitted as
    /// the reply streams (and on the finalizing flush), so a conversation loop
    /// can speak before the turn ends. Clients that are not narrating a live
    /// turn simply ignore it.
    fn on_speak(&self, text: String);
    fn on_config(&self, options: Vec<ConfigOption>);
    fn on_permission_request(&self, request: PermissionRequest);
    /// A standard ACP elicitation form. This is the portable counterpart of
    /// the Goose unstable form callback; answer it with
    /// [`Core::respond_elicitation`].
    fn on_elicitation_request(&self, request: ElicitationRequest);
    /// A session was deleted successfully on the server. Clients clear only
    /// their matching local state; rejected deletes never emit this event.
    fn on_session_deleted(&self, session_id: String);
    fn on_session_touched(&self, session_id: String, title: String, updated_at: String);
    fn on_projects(&self, projects: Vec<ProjectSummary>);
    /// A roam peer's lifecycle line (CONTRACT §6).
    fn on_roam_peer_status(&self, label: String, status: String);
    /// A roam peer's `session/list` result, ids prefixed `roam:<peer>:<id>`.
    fn on_roam_sessions(&self, label: String, sessions: Vec<SessionSummary>);
    /// A fresh session created on a roam peer (`session/new` reply), raw id
    /// (NOT prefixed — the UI prefixes it for routing).
    fn on_peer_new_session(&self, label: String, session_id: String);
    /// The live turn's run id for a session, or empty when the run ended
    /// (gap 1: makes session/steer reachable).
    fn on_active_run(&self, session_id: String, run_id: String);
    /// Slash commands the server can execute right now (gap 2: autocomplete).
    fn on_commands(&self, commands: Vec<SlashCommand>);
    /// An open/resume FAILED and nothing was substituted: the server rejected
    /// `session/load` for `session_id` (a stale/archived id), or the core had
    /// no connection configuration to attempt it with. The core binds NO new
    /// session and repaints nothing — whatever the client is showing stands,
    /// and the client decides: retry the open, or start a fresh chat
    /// explicitly (`new_session`). An answer to an intent the client issued,
    /// so it is never gated by which chat happens to be on screen
    /// (grouse#19: a silent `session/new` here was the "tapped a thread, got a
    /// blank one" defect).
    fn on_session_open_failed(&self, session_id: String, message: String);
    /// A session load/new just BOUND successfully: the store has been painted
    /// and the connection adopted the session. The counterpart of
    /// [`Self::on_session_open_failed`], so a client can stop inferring "did my
    /// open work?" from Window/Ready arrivals and watchdog timers.
    ///
    /// `session_id` is the DISPLAY id (`roam:<peer>:<id>` for a peer chat).
    /// Emitted exactly once per successful bind, including a live-wire reuse
    /// and a handshake Resume, before/alongside Ready. Never for a failed open
    /// or a bind-only load (the live-turn exception, where the server's replay
    /// cannot contain the streamed reply). Required, not defaulted: uniffi
    /// refuses defaults on an exported callback interface — a client with no
    /// open-progress UI still states its no-op here.
    fn on_session_opened(&self, session_id: String);
    /// The My Day tab's lists
    /// (`{"open": [...], "done": [...], "tasks": [...], "errors": {...}}`), from
    /// assistant-state's `state_items` and `task_list` over a deterministic
    /// `tools/call` — no model turn. `open`/`done` are items (loops); `tasks` is
    /// handed-over work (`running` or waiting for `review`). Emitted on every
    /// refresh and after every task action.
    fn on_tasks(&self, tasks: String);

    /// The conversation a thread's chat lives in, ready to be opened.
    ///
    /// Emitted by `open_thread` once the label is RESOLVED (from the map, or after
    /// minting one) — and only then, because the core does not open it: binding a chat
    /// is the client's ordinary `open_session` path, with its turn state, tools and
    /// title. Having the core bind it instead was a real defect (2026-11-04): its
    /// ready-arrival carried an id the client had never asked to display, so every
    /// guard that keeps a late `Ready` from stealing the screen refused it, and the
    /// tap left the reader in the previous chat — often the Assistant thread — while
    /// the panel showed a thread it had not opened.
    fn on_thread_ready(&self, label: String, session_id: String);

    /// A full replay's progress (`refresh_session` with `Full`).
    ///
    /// `loaded` counts MESSAGES the replay has ingested, `total` is the
    /// session's `messageCount` as the server last reported it (`0` when
    /// unknown), and `done` fires once when the replay ends. A normal open —
    /// `Quick`, which suppresses or tail-merges — reports nothing: it has no
    /// full replay to describe. One `done` per reload is the client's signal to
    /// put the bar away, so it does not have to infer completion.
    fn on_replay_progress(&self, session_id: String, loaded: i64, total: i64, done: bool);

    /// A shared file's download: progress, then the local path or the failure.
    ///
    /// `path` is the SERVER-side path — the same value in the `ItemKind::File`
    /// row's `files[0].path` — so a UI can key its per-row state on it without
    /// tracking request order. Every client must implement it (a no-op is
    /// fine); the
    /// parity ledger demands a disposition per client (`listener.on_file`).
    fn on_file(&self, event: crate::attachments::FileEvent);

    /// The dev advisor's review of the turn that just ended, on `session_id`.
    ///
    /// The dev advisor's notes on the turn that just ended, from a SECOND model call on a
    /// hidden session (see `advisor.rs`, `docs/ADVISOR.md`). Never part of the transcript: the
    /// notes describe the work, so replaying them would send the review back to the model as
    /// history. Clients show them beside the turn; the list is never empty (a review with
    /// nothing to say is not emitted at all) and each note carries its own severity.
    fn on_advisor_report(&self, session_id: String, notes: Vec<AdvisorNote>);

    /// Side-channel work this client is holding on to but cannot see (gh#121).
    ///
    /// `kind` is the work's label (`"advisor"` for a dev-chat review, `"labels"`
    /// for a tool-run label pass) and `count` how many passes of that kind are
    /// running now — 0 when the last one ended. The advisor's review runs on a
    /// hidden session AFTER the visible turn's `on_run_ended`, so a client that
    /// holds the process only for in-flight turns released its foreground
    /// service and wake lock while the review was still spending tokens on the
    /// wire; a phone going to sleep then cancelled it. Clients add `count > 0`
    /// kinds to whatever they hold, and release when every count is 0 again.
    fn on_hidden_work(&self, kind: String, count: i32);
}

// Unstable events (CONTRACT §5). The declaration's source of truth lives in
// `grouse-unstable`; expanding it HERE keeps uniffi's namespace `grouse_core`
// so generated Kotlin/Swift bindings keep their existing names and checksums.
grouse_unstable::declare_grouse_unstable_listener!();
pub use grouse_unstable::UNSTABLE_INTENTS;

// ---------------------------------------------------------------------------
// Core internals
// ---------------------------------------------------------------------------

/// Intents that wait for the connection to reach `Ready` (CONTRACT §4:
/// "send_prompt/set_config_option/tool queries queue until ready, then flush
/// in order").
enum PendingIntent {
    SendPrompt(Prompt, Vec<crate::attachments::UploadedFile>, Option<SendExpect>, String),
    SetConfig(String, String),
    /// An explicit open that arrived while a replay/page owned the session.
    /// Coalesced by session id; `force` is sticky so a full refresh is never
    /// downgraded by a later quick open.
    OpenSession { session_id: String, force: bool },
}

/// The steps of a running turn that do not carry a model label yet, oldest first.
///
/// This INCLUDES the newest step: a step's chip appears when its call lands, and
/// by then the thinking that opened it is complete, so there is nothing to wait
/// for — leaving it out meant the chip the reader is actually looking at kept its
/// raw first line of thinking for the rest of the turn.
pub(crate) fn unlabeled_steps(turn_runs: &[String], labeled: &HashSet<String>) -> Vec<String> {
    turn_runs
        .iter()
        .filter(|id| !labeled.contains(*id))
        .cloned()
        .collect()
}

/// How many of a turn's steps the end-of-turn summarizer labels. A step is one
/// thinking burst plus the calls it ran, so a long loop is many steps; past this
/// the rest keep their provisional label instead of queueing a huge request.
/// How long a hidden session's failure blocks a retry (see
/// `CoreState::hidden_backoff`). Long enough that a failing path cannot mint an
/// agent per pass — the ~45s cadence that produced 30-40 hidden sessions per half
/// hour — and short enough that a transient server restart heals by itself.
const HIDDEN_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

const MAX_SUMMARIZED_STEPS: usize = 40;

/// How long after a call lands the OPEN phase gets its first label attempt.
/// Long enough that a fast burst of calls is framed once, not once per call.
const LABEL_OPEN_DEBOUNCE_MS: u64 = 700;

/// How many times one phase may be re-labelled while it grows. A silent loop
/// keeps a phase open for the whole turn; without a cap every call would be a
/// model request.
const MAX_LIVE_LABELS: u8 = 3;

/// Minimum gap between live label attempts for the same phase.
const LABEL_MIN_GAP_MS: u64 = 1500;

/// One phase handed to the label summarizer.
///
/// `calls` is how many tool calls the phase held when this framing was taken:
/// the end-of-turn pass rewrites a phase only if it has GROWN since its last
/// label, so a phase that was already labelled while the turn ran is not paid
/// for twice.
#[derive(Clone, Debug)]
pub(crate) struct LabelRun {
    pub id: String,
    pub thought: String,
    pub tools: Vec<String>,
    pub narration: String,
    pub calls: usize,
}

/// The config keys the dev advisor's model comes from — the OPERATOR's choice, not a
/// client preference.
///
/// Read from the goose server itself (`_goose/unstable/config/read`), which consults the
/// server PROCESS ENVIRONMENT before its config.yaml (verified live: `HOME` answers
/// `/state`). So one `GROUSE_ADVISOR_MODEL=…` on the goose host is what both clients use,
/// with nothing to set in either app and nothing to keep in sync — which is the whole
/// reason it is an env var and not a picker.
///
/// Uppercase on purpose: the env lookup uppercases the key anyway, and the config.yaml
/// fallback matches the key VERBATIM, so an uppercase key is the spelling that works in
/// both places (goose's own keys are uppercase for the same reason).
pub const ADVISOR_MODEL_KEY: &str = "GROUSE_ADVISOR_MODEL";
/// Same, for the provider. Optional: a box with one provider only needs the model, and a
/// model pinned without its provider is resolved against whatever provider the hidden
/// session already has — which is why setting both is the reliable shape.
pub const ADVISOR_PROVIDER_KEY: &str = "GROUSE_ADVISOR_PROVIDER";
/// Operator review priorities for the dev-session advisor: free text, read from the chat's own
/// goose and put ABOVE the turn in the review prompt (docs/ADVISOR.md). A project keeps its own
/// in `.grouse/ADVISOR.md`, which the advisor reads itself.
pub const ADVISOR_RULES_KEY: &str = "GROUSE_ADVISOR_RULES";

/// The config keys the run-label summarizer's model comes from, as an OVERRIDE
/// on the chat's own model.
///
/// Optional: unset means labels follow the chat's provider/model (the hidden
/// summarizer session is pinned to them and re-pinned when the chat's pick
/// changes). Set either key to put labels on something cheaper and faster than
/// the chat model: a few words from a small local model answer in tens of
/// milliseconds where a cloud model costs a second or two — the difference
/// between a chip that names itself while you watch and one that arrives after
/// the turn.
pub const LABEL_MODEL_KEY: &str = "GROUSE_LABEL_MODEL";
/// Same, for the provider (see [`ADVISOR_PROVIDER_KEY`] for why both are useful).
pub const LABEL_PROVIDER_KEY: &str = "GROUSE_LABEL_PROVIDER";

/// How many trailing messages ONE backfill page asks the wire for. Pages are
/// bounded so a scroll-back never waits on a whole transcript, and so a slow
/// link still delivers something.
const PAGE_MESSAGES: usize = 120;

/// How long the background fill waits between pages. Slow on purpose: the user
/// is reading the recent part, and each page re-reads the session server-side.
const FILL_DELAY_MS: u64 = 600;

/// Largest backlog the background fill chases on its own. Past this the server
/// has no backwards cursor, so reaching the origin means re-streaming the whole
/// conversation over the live wire: the geometric tail makes a huge thread's
/// fill a series of multi-thousand-message replays (a 2,110-message replay
/// measured 4.4 s). The fill's in-flight page is the likely blocker when a
/// live session opened a 5,580-message thread and the next chat's `session/load`
/// stayed unanswered for 30+ s. A deeper history is fetched on demand by
/// `load_older` when the reader scrolls back.
const FILL_MAX_BACKLOG: usize = PAGE_MESSAGES;

/// Largest trailing window a background-fill page may ask the wire for. Guards
/// the case where the store already holds many rows: `held + PAGE_MESSAGES`
/// would otherwise re-stream all of them with nobody waiting.
const FILL_MAX_TAIL: usize = 4 * PAGE_MESSAGES;

/// Pages that may fail before the cursor closes for this open. A wire that
/// cannot serve a page must not turn scroll-back into a retry storm; the next
/// open re-probes from scratch.
const PAGE_FAILURES: u32 = 2;

/// Bound on one backfill page. `session/load` has no timeout of its own (a full
/// replay can legitimately take minutes), but a page the user is SCROLLING for
/// must not pin the session forever: the wire reports a dead link, and this
/// covers the case where it does not.
const PAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Fallback freshness poll for servers that do not broadcast another ACP
/// connection's session updates. It is connection-scoped, not a scheduler daemon.
const SYNC_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Why a page was fetched.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PageReason {
    /// The user scrolled back to the origin: answer them when it lands.
    Scroll(usize),
    /// The background fill: nobody is waiting, emit nothing.
    Fill,
}

/// The server-side history a session still owes, and the page in flight that is
/// fetching it (docs/TRANSCRIPT_MODEL.md, "Windows").
#[derive(Debug, Clone, Default)]
struct Backfill {
    /// Leading messages the last `session/load` withheld (`_meta.replaySkipped`).
    /// `0` once the store reaches the conversation's origin.
    skipped: usize,
    /// Token of the page in flight; `None` when idle. One page per session, and
    /// a page that lands after its session moved on compares this and drops
    /// itself.
    page: Option<u64>,
    /// Monotone source for [`Self::page`] tokens.
    page_seq: u64,
    /// The tail the last load or page asked for. The wire has no backwards
    /// cursor, so each page asks for MORE trailing messages than the last and
    /// the overlap is dropped by item id.
    tail: usize,
    /// Cancels the background fill: bumped by every new load, by a forced
    /// reload, and when the chat stops being the one on screen.
    fill: u64,
    /// Consecutive failed pages (see [`PAGE_FAILURES`]).
    failures: u32,
    /// A scroll-back that arrived while a page was already in flight: how many
    /// older items it asked for. The page in flight answers it when it ends —
    /// without this the client's cursor would spin, because a page started by
    /// the background fill emits nothing.
    wait: Option<usize>,
}

/// The single open this core is waiting to confirm on the CURRENT wire.
///
/// A load/new announces success once, on the bind — not on every status
/// change. `expected` names the session for a Resume (the id the UI asked to
/// open); `None` is a fresh `session/new`, whose id is only known from the
/// reply. Generation-bound: a superseded wire's Ready must not announce a
/// session for the wire now live, and a failed open clears the watch so the
/// advisory Ready that follows a rejected load emits nothing.
#[derive(Debug, Clone)]
struct OpenWatch {
    gen: u64,
    expected: Option<String>,
}

/// The core's authoritative state, guarded by `CoreInner::state`.
#[derive(Default)]
struct CoreState {
    status: ConnectionStatus,
    sessions: Vec<SessionSummary>,
    /// Per-session cwd from `session/list` — resume-cwd resolution (never guess).
    session_cwds: HashMap<String, String>,
    /// Per-session `updatedAt` — drives cache freshness + the touched sidebar.
    session_freshness: HashMap<String, String>,
    config: Vec<ConfigOption>,
    /// The `(provider, model)` each chat is running on, learned from its config
    /// options (session/new|load replies, `config_option_update` notifications,
    /// and our own set_config_option picks). Keyed by display id.
    ///
    /// A hidden session minted with bare `session/new` gets the SERVER default
    /// provider/model, not the chat's picker — so the run-label summarizer reads
    /// this back to follow the chat's own model (see `hidden::label_model_pin`).
    session_models: HashMap<String, (Option<String>, Option<String>)>,
    /// The config option list each chat last reported (provider, model, effort,
    /// …), keyed by display id. A chat reopened while ITS turn is streaming
    /// binds locally with no `session/load` (see `open_session_inner`), so its
    /// picker options are re-emitted from here instead of leaving the previous
    /// chat's on screen.
    session_configs: HashMap<String, Vec<ConfigOption>>,
    /// Sessions whose config list has actually been reported. Unlike a map
    /// lookup, this distinguishes "never seen" from a full empty list.
    session_config_known: HashSet<String>,
    /// The server the connection (and reconnects) use.
    last_config: Option<ServerConfig>,
    /// Display ids with a turn on the wire. A turn in chat A must not gate
    /// chat B — the two may even be different connections (a roam peer and the
    /// main wire), and goose multiplexes prompts per session.
    in_flight: HashSet<String>,
    /// The store may NOT be a complete copy of the server's transcript: a turn
    /// was in flight (or ended in error) and the last rows are partial. Drives
    /// two things: `save_cache_for` writes an EMPTY `updatedAt` stamp for an
    /// incomplete store (so it can never read back as "fresh" and suppress the
    /// replay that would complete it), and a non-fresh reconnect asks for a FULL
    /// replay instead of a bounded tail-merge, since a merge anchors onto rows
    /// that may be truncated. Keyed by display id: a turn on one chat must not
    /// mark another chat's cache partial (parallel peers make that real).
    incomplete: HashSet<String>,
    /// Per-purpose cool-off after a hidden session FAILED to be created or used:
    /// the instant of the last failure. A hidden session is a whole goose agent
    /// (extensions leased, MCP servers spawned), so a path that re-mints one per
    /// retry is a process factory — measured 2026-11-06: ~500 hidden sessions a
    /// day and 75 `attachments-mcp` children under the roam agent. Each of the
    /// three creators (My Day host, file fetch, step labels) drops its cached
    /// session on ANY failure, which is right for recovery and wrong as a retry
    /// policy. Keyed by purpose, not by session: "" = the main wire's My Day
    /// host, "file:<label>" a peer's fetch host, "labels:<slot>" the summarizer.
    hidden_backoff: HashMap<String, std::time::Instant>,
    /// Per-session pending intents (key is sessionId, "" for global/no-session).
    /// Prompts queued in one chat must not leak into another.
    pending: HashMap<String, VecDeque<PendingIntent>>,
    /// Full-refresh invalidation is deferred until a replay succeeds. The value
    /// is a unique claim token: an old replay must not consume a newer
    /// connection's claim. Failed or cancelled refreshes preserve rollback.
    pending_cache_invalidation: HashMap<String, CacheInvalidationClaim>,
    next_pending_id: u64,
    /// Exponential backoff state (500ms·2^n, cap 15s, 6 attempts; reset on Ready).
    reconnect_attempts: u32,
    /// Bumped to invalidate pending reconnect timers (a newer connect wins).
    reconnect_gen: u64,
    /// Bumped per connection so a superseded connection's teardown is inert.
    conn_gen: u64,
    /// Generation of the connection-scoped freshness poll, if one is running.
    sync_poll_gen: u64,
    /// The handshake-time open waiting to be confirmed on this generation.
    open_watch: Option<OpenWatch>,
    /// Explicit `disconnect()`: no reconnect, and statuses surface Disconnected.
    user_disconnect: bool,
    /// Remote-change resync: session_info_update debounce generation.
    touch_gen: u64,
    /// Follow-up probes left in the current resync cycle (desktop m_resyncTicks).
    resync_ticks: i32,
    /// Last probed (updatedAt, messageCount) per DISPLAY id — the "did it move?"
    /// comparison. One global tuple let a probe for chat B overwrite chat A's
    /// baseline, so A's next touch either replayed a harmless update or (worse)
    /// compared against B's stamp and missed a real one.
    sync_stamps: HashMap<String, (String, i64)>,
    /// A `session_info_update` for THIS session arrived while our own turn was
    /// in flight. Its debounce cannot resync mid-turn (the replay would drop the
    /// stream reply), but it must not be forgotten: `finish_turn` used to stamp
    /// the cache from the server and re-baseline the move test, so those remote
    /// rows were never fetched. Keyed by display id, like `in_flight`.
    touched_during_turn: HashSet<String>,
    /// Ask the model to rewrite each tool run's label at the end of a turn
    /// (issue #13). On by default; costs one short inference per turn, spent on
    /// a hidden session so it never appears in a chat.
    run_summaries: bool,
    /// Review every dev-session turn on a hidden session (the Dev settings switch).
    /// GLOBAL, not per session: the point is "my dev chats get a second opinion", and
    /// a per-chat flag would be one more thing to remember to set.
    advisor: bool,
    /// Each session's MODE (`chat` / `dev`), from what this client created and from
    /// every list it has seen. The advisor's trigger needs it at turn end, which is
    /// long after the list that taught us.
    session_modes: std::collections::HashMap<String, String>,
    /// The server's slash commands for the current session, as last announced
    /// (`available_commands_update`). Re-emitted merged with Grouse-local
    /// commands (see [`merged_commands`]) when the advisor switch changes.
    server_commands: Vec<SlashCommand>,
    /// Sessions whose `session/load` replay is in progress. Replayed thought
    /// chunks are framing for the following tool run, not rows of their own.
    /// Shared by every transport, so the rule is one rule.
    replaying: HashSet<String>,
    /// Sessions whose replay rows must be DISCARDED: the load was planned from a
    /// cache that is already current, so the tail the server sends is a second
    /// copy of rows on screen. One gate for both wires — the spine used to carry
    /// it on its connection (and the peer had none, so the peer's fresh-cache
    /// opens appended the last turn again).
    suppressing: HashSet<String>,
    /// A failed/cancelled replay is rolling its snapshot back. Keep this hold
    /// separate from `suppressing`: `end_replay` clears the latter, but must not
    /// reopen admission until the rollback has finished.
    replay_admission_hold: HashSet<String>,
    /// An open is painting/verifying a session but has not reached `begin_replay`
    /// yet. The token prevents an old connection's cleanup from releasing a
    /// newer open's claim.
    opening: HashMap<String, (u64, u64)>,
    /// Chat → the run a probe found running there, while no live row of it has
    /// reached this client. Such a run is followed by polling
    /// (`Core::follow_adopted_run`); the first live row removes the entry.
    unstreamed_runs: HashMap<String, String>,
    /// Sessions whose replay runs behind rows already on screen (a merge
    /// catch-up): no progress events (see `DispatchHost::quiet_replay`).
    quiet_replays: HashSet<String>,
    /// Message ids the replay in flight has ingested, per session — the
    /// numerator of the reload bar. Cleared when that replay ends.
    replay_seen: HashMap<String, HashSet<String>>,
    /// Each session's message count as the server last reported it (`0` =
    /// unknown): the reload bar's denominator, so it reads "412 / 4215" instead
    /// of spinning.
    message_counts: HashMap<String, i64>,
    /// The live turn's run id per displayed session (main or peer). A run ends
    /// only when one was actually started, so a bare title update cannot clear
    /// the app's busy/steer state.
    active_runs: HashMap<String, String>,
    /// The run id that ENDED each session's last turn, once the SERVER said so
    /// (`activeRunId: null`, or the `session/prompt` reply). A `session_info_update`
    /// that repeats a dead run id must not re-arm it: the client marks a chat busy
    /// the moment it sees an id, and there is no second end to clear it — so the
    /// chat sat on "working…", the composer said "Queue message…", and a retyped
    /// message was parked instead of sent (measured 2026-11-08 on a roam chat,
    /// whose resync touches re-announce the last run). Deliberately NOT filled by
    /// `turn_lost`: a wire that dropped mid-turn leaves the run alive on the host,
    /// and its re-announcement after the reconnect is the only way to re-adopt it.
    ended_runs: HashMap<String, String>,
    /// Per-session backfill bookkeeping (docs/TRANSCRIPT_MODEL.md, "Windows").
    backfill: HashMap<String, Backfill>,
    /// Each session's plain tool runs for the turn in flight, oldest first.
    /// The end-of-turn summarizer drains this; shared by every transport.
    turn_runs: HashMap<String, Vec<String>>,
    /// The last few turn-lifecycle events, for a chat that will not stop saying
    /// "working". A turn ends where nothing else can observe it (a notification
    /// and a response, either of which can be lost), so when it goes wrong the
    /// client cannot tell which arrived: this records the decisions themselves.
    turn_log: std::collections::VecDeque<String>,
    /// Runs of the current turn that already carry a MODEL-written label. A
    /// closed step is labelled while the turn runs, so without this every later
    /// pass would re-ask for the steps before it. Cleared when the turn ends.
    labeled_runs: HashSet<String>,
    /// Steps handed to the label pass while one was already in flight, per
    /// endpoint slot. Dropping them (the old behaviour) left a turn's last step
    /// on its provisional label whenever a debounced pass happened to be
    /// running; the pass that finishes drains this, so every step is rewritten.
    label_pending: HashMap<String, Vec<LabelRun>>,
    /// Call count of each phase when it last received a model label, so the
    /// end-of-turn pass does not rewrite a phase that has not grown since.
    label_counts: HashMap<String, usize>,
    /// Generation of the live labelling pass (see `schedule_step_labels`):
    /// a newer closed step supersedes the pending pass, so a burst of steps
    /// coalesces into one request instead of one per step.
    label_gen: u64,
    /// Live label attempts per run in the turn in flight (see
    /// `label_open_step`): a growing phase improves a few times, not per call.
    label_attempts: HashMap<String, u8>,
    /// When each run's last live label was attempted, for the minimum gap.
    label_last: HashMap<String, std::time::Instant>,
    /// Endpoints whose hidden summarizer session is mid-request. Two passes
    /// asking at once would interleave their prompts on ONE hidden session and
    /// apply each other's labels.
    summarizer_busy: HashSet<String>,
    /// Side-channel work in flight by kind ("advisor" / "labels"): the count after
    /// the last `on_hidden_work` announcement (gh#121). Kept so a client can ask
    /// `Core::hidden_work()` on resume instead of having missed an edge.
    hidden_work: HashMap<String, i32>,
    /// Hidden run-label summarizer sessions currently in flight (display ids).
    summarizer_ids: HashSet<String>,
    /// Text streamed by those summarizer sessions.
    summarizer_replies: HashMap<String, String>,
    /// One reusable hidden summarizer per endpoint (`""` = main, else the peer
    /// label): `(display id, wire id)`. Truncated after every use.
    summarizer_sessions: HashMap<String, (String, String, String)>,
    /// The `(provider, model)` operator pin last applied to each cached hidden
    /// summarizer session (same slot keys as `summarizer_sessions`). The pin is
    /// RE-READ before every review: a config change (e.g. the Advisor model row on a
    /// Roam endpoint) must not wait for the hidden session to be re-minted — the
    /// server holds the model on the session, so a cached one kept the old model
    /// forever and the new setting appeared never to take effect.
    summarizer_pins: HashMap<String, (Option<String>, Option<String>)>,
    /// When each chat's presence badge was last asked about (`probe_active_runs`,
    /// grouse#62). Bounds the drawer probe: one round trip per chat per
    /// `PRESENCE_PROBE_EVERY`, so reopening the drawer is cheap.
    presence_probed_at: HashMap<String, std::time::Instant>,
    /// When a presence BATCH was last taken (`probe_active_runs`, grouse#62): a
    /// drawer open, a list refresh and a foreground return arriving together must
    /// not walk the list in successive slices. One batch per `PRESENCE_PROBE_EVERY`.
    presence_probe_at: Option<std::time::Instant>,
    /// The ask each chat's current turn is answering, captured when the prompt was sent: a
    /// user message typed MID-turn must not become the "request" the review measures against.
    turn_ask: HashMap<String, String>,
    /// The bubble the current turn started after (`TranscriptStore::mark`), so the review reads
    /// THIS turn's reply instead of "everything after the last user row" — a steer is a user row
    /// and the store's agent role is `agent`, and both broke that walk (2026-12-02).
    turn_mark: HashMap<String, Option<String>>,
    /// The finished turn's `(ask, what the agent said, what the user added mid-turn)`, taken at
    /// SEAL time and consumed by the review.
    ///
    /// Snapshotted rather than re-read: `finish_turn` drains the queue before the review runs, so
    /// by then the store and `turn_ask` may already belong to the NEXT turn — which is exactly why
    /// the ask was empty and the reply "not there" (2026-12-02).
    turn_review: HashMap<String, TurnSnapshot>,
    /// The LAST sealed turn of each chat, kept after `turn_review` is consumed by the
    /// automatic review: the Grouse-local `/advisor` slash command reviews it on demand.
    last_turn_review: HashMap<String, TurnSnapshot>,
    /// Notes the advisor has raised and the agent has not answered yet, per chat. Usually
    /// emptied within a second by `maybe_follow_up`; they wait here when the chat is busy or its
    /// owner is not ready, and `finish_turn` retries.
    advisor_notes: HashMap<String, Vec<AdvisorNote>>,
    /// Chats with a follow-up turn in flight or being sent. That turn is never reviewed: without
    /// this a cautious advisor and a cooperative agent would answer each other forever, one turn
    /// at a time.
    advisor_followup: HashSet<String>,
    /// Bumped for every HUMAN prompt sent into a chat. A review carries the epoch of the turn it
    /// reviews; when the chat has moved on by the time the notes are ready they are dropped
    /// instead of answered. Measured 2026-12-11: 84 of 84 follow-ups in one dev chat arrived as a
    /// second user message directly before the reader's own, so the agent spent the turn saying
    /// "that note is about a turn I didn't take".
    advisor_epoch: HashMap<String, u64>,
    /// The advisor's review prompt while it is running: the endpoint and the hidden session's
    /// wire id, so a human send can CANCEL it rather than let it finish a review nobody will read
    /// (the same reason the follow-up turn itself is cancelled).
    advisor_review: HashMap<String, (Arc<dyn crate::session::ChatEndpoint>, String)>,
    /// Reviews whose prompt response was lost with the wire while the hidden session's reply
    /// may already be stored on the server. Resynced by export when the endpoint is Ready
    /// again (see `Core::recover_advisor_review`), so a link that drops mid-review loses
    /// nothing instead of leaving the advisor silent.
    advisor_pending: HashMap<String, PendingAdvisorReview>,
}

/// A review that finished (or may finish) on the server while the client lost the
/// wire before consuming its reply.
#[derive(Clone)]
pub(crate) struct PendingAdvisorReview {
    /// Wire id of the hidden review session on the endpoint that holds the reply.
    pub wire: String,
    /// The chat's human-send epoch when the reviewed turn sealed.
    pub epoch: u64,
    /// Export attempts so far (the model may still be running when the link returns).
    pub attempts: u8,
}

/// What a review is given about the turn it is reviewing, captured the moment the turn sealed.
#[derive(Default, Clone)]
pub(crate) struct TurnSnapshot {
    pub ask: String,
    /// What the agent told the user.
    pub reply: String,
    /// What the user said DURING the turn (a steer, or a message typed while it ran).
    pub steers: String,
    /// The turn's tool-run ids, in order.
    pub runs: Vec<String>,
    /// The chat's human-send epoch when this turn ended. A review may only
    /// deliver when it still matches: any prompt the reader sent since makes the
    /// notes advice about a turn they have already left behind.
    pub epoch: u64,
    /// This turn was the advisor's own follow-up (the agent answering notes). It is
    /// never reviewed; the marker is captured HERE, at seal, so a turn the reader
    /// sends in between can neither consume it nor be mistaken for it.
    pub followup: bool,
}

/// Owns one main-wire open claim until the load/ready path finishes. The token
/// makes Drop harmless if a newer open has already claimed the same session.
struct OpenGuard {
    core: Core,
    key: String,
    token: u64,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.core.release_open(&self.key, self.token);
        // Prompts parked during paint/verification/replay become eligible only
        // after this exact claim is gone.
        self.core.flush_pending();
    }
}

struct CoreInner {
    listener: Arc<dyn CoreListener>,
    /// Keeps the portable Core listener registered as the fallback for standard
    /// ACP forms. The unstable shim's explicit listener takes precedence when
    /// both are active for the same owner.
    _server_requests: crate::spine::ServerRequestListenerGuard,
    /// Outbound image rescale (CONTRACT §8.1): every `PromptBlock::Image` the
    /// UI hands in is downscaled to imgrescale::MAX_EDGE before it reaches the
    /// wire, the echoed row and the transcript. A UI setting (persisted
    /// client-side); the core just applies it. Default ON.
    image_rescale: std::sync::atomic::AtomicBool,
    /// GR0USE FEATURES — one switch over everything this client offers that stock goose does
    /// not (docs/NON_STANDARD.md): the assistant stack (My Day, threads, the Assistant chat,
    /// the thread map and notes), push notifications, the dev advisor, and the tool-run
    /// labels. OFF is "a plain goose client": none of those calls are made, no grouse tag is
    /// written at `session/new`, and the UIs hide the entry points. Default ON so a client
    /// that never sets it keeps its old behaviour.
    features: std::sync::atomic::AtomicBool,
    /// Sub-switch under `features`: the versioned grouse-tools MCP contract (files,
    /// notifications, My Day/threads). Default ON so an upgrade keeps existing behavior.
    grouse_tools: std::sync::atomic::AtomicBool,
    /// Sub-switch under `features`: the assistant stack (My Day, threads, the Assistant chat).
    /// Off while `features` is on is a grouse client that does not use the operator's
    /// assistant — a stock-goose-plus-medical-records deployment, for instance.
    assistant: std::sync::atomic::AtomicBool,
    /// Opt-in project memory/instructions. Default OFF so existing Goose projects
    /// keep their legacy behavior until the client explicitly enables the new path.
    projects: std::sync::atomic::AtomicBool,
    /// The project catalog has been loaded; tag-based grouping may be read even
    /// when the project memory editor is off.
    project_tags: std::sync::atomic::AtomicBool,
    /// Every session's transcript store, keyed by display id, with the one
    /// display gate the UI follows. Both transports feed it.
    hub: Arc<crate::session::SessionHub>,
    /// Dumb per-session transcript I/O under a default data dir (CONTRACT §7.4;
    /// the skeleton's constructor carries no CacheDir, so the core defaults it).
    cache: Arc<CacheStore>,
    /// Serializes endpoint identity changes with list publication and
    /// destructive cache invalidation. UI listeners are invoked outside it.
    endpoint_lock: Mutex<()>,
    /// True while an endpoint swap has released the lock for deferred UI
    /// emissions. Main-wire publishers stay out until the swap is complete.
    endpoint_transitioning: std::sync::atomic::AtomicBool,
    state: Mutex<CoreState>,
    /// The live main connection + its task (recreated per connect).
    conn: Mutex<Option<Arc<crate::spine::Conn>>>,
    /// Project association waiting for the next `session/new` to become Ready.
    pending_project: Mutex<Option<String>>,
    conn_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The roam peer registry (CONTRACT §6); chat routes to the last-opened
    /// session's owner.
    peers: Mutex<Vec<Arc<RoamPeer>>>,
    active_peer_label: Arc<RwLock<Option<String>>>,
    /// The `Arc` this core is owned by, for handing itself to connections as
    /// the shared dispatch host (set once, right after construction).
    self_ref: std::sync::OnceLock<std::sync::Weak<Core>>,
    /// The hidden session the My Day tab's task calls run on (`_meta.hidden`,
    /// mode auto — see `tasks.rs`). Dropped on any failed call, which is what
    /// recovers from a server restart and from goose evicting the session.
    tasks_session: Mutex<Option<(u64, String)>>,
    /// Incremented whenever the main endpoint identity changes. Hidden-session
    /// creation captures it and refuses to publish a host into the new identity.
    hidden_generation: std::sync::atomic::AtomicU64,
    /// Hidden sessions (one per endpoint) that server -> client file fetches run
    /// on: `_meta.hidden`, `session/set_mode auto`. A deterministic `tools/call`
    /// is refused on a chat session in approve/smart_approve mode ("app tool
    /// calls require auto mode"), and a download must never depend on the mode
    /// the user picked for that conversation. Keyed by endpoint and target
    /// session, since Main and Roam sessions can have different cwds.
    /// Hidden host wire id and the cwd it was created with. The cwd is checked
    /// on every reuse so a session moved between directories cannot inherit an
    /// old host.
    file_sessions: Mutex<HashMap<String, (String, String)>>,
    /// Every thread label's own conversation, as assistant-state reports it
    /// (`thread_sessions`, schema v6). Kept here rather than in a client because a
    /// per-client map FORKED the conversation: measured 2026-11-01, "Thread: Global
    /// entry" existed twice — 82 and 99 messages, 21 minutes apart, one per device.
    /// Refreshed with the My Day lists; the label set that needs one is derived from
    /// those same rows.
    thread_map: Mutex<std::collections::BTreeMap<String, String>>,
    /// The canonical/legacy pair each tool GROUP answered with on this ENDPOINT.
    /// Key = `<peer label>:<group>`; value = `grouse-tools` or the legacy key. Canonical
    /// is always tried first; only an explicit unknown-tool answer selects the fallback.
    tool_prefix: Mutex<HashMap<String, String>>,
    /// Serialises My Day refreshes.
    ///
    /// A refresh is not just a read: it MINTS thread conversations, and two of them
    /// running at once both see "no mapping" and both create one. Measured 2026-11-04:
    /// six identical "Thread: Lodgepole pth1r" sessions inside two seconds, because a
    /// tab open, a panel refresh and the post-open refresh all raced. The lists are
    /// cheap; serialising them costs nothing and makes creation one-at-a-time.
    tasks_refresh_lock: tokio::sync::Mutex<()>,
    /// The context notes each thread's chat should carry, from the last refresh.
    ///
    /// Kept so a TAP can seed, not just a mint: a thread created before the relay could
    /// write (or mapped by hand, or whose mint-time note failed silently) would otherwise
    /// open blank forever — "pre-opened with the context" is only true if the notes land.
    /// Re-offering them on every open is safe because the relay writes each one once and
    /// refuses after that (`note_params` keys on the row), so this needs no state of its
    /// own beyond the text.
    last_notes: Mutex<std::collections::BTreeMap<String, Vec<crate::tasks::ContextNote>>>,
    /// The open board rows by id, from the last refresh: what opening an ISSUE chat
    /// needs (title, area, note) without another round trip.
    issue_rows: Mutex<std::collections::BTreeMap<String, crate::tasks::IssueRow>>,
}

/// A file the app wants to attach, read on demand.
///
/// The bytes stay on the app's side of the boundary: the core pulls them one
/// chunk at a time, so a 100 MB file costs one chunk of memory rather than two
/// copies of the whole file (one in the app, one in Rust). The app therefore
/// owns only what only it can do -- resolving a content URI or a native path
/// and handing back bytes -- while every protocol rule stays in
/// `attachments.rs`.
#[uniffi::export(with_foreign)]
pub trait FileSource: Send + Sync {
    /// The name the file is shown and stored under.
    fn name(&self) -> String;
    /// MIME type, best effort; the server sniffs when this is wrong.
    fn mime(&self) -> String;
    /// Total bytes. Must be the real length: the server checks it at commit.
    fn size(&self) -> u64;
    /// Bytes at `offset`, at most `len`. A SHORT read means end of file; the
    /// core refuses to continue on one, because that is an app bug and a
    /// half-uploaded file must never look complete.
    fn read(&self, offset: u64, len: u32) -> Vec<u8>;
}

/// The stable interface (CONTRACT §3).
#[derive(uniffi::Object, Clone)]
pub struct Core {
    inner: Arc<CoreInner>,
}

/// Panic messages seen by this process, for the turn log.
///
/// A panic inside a spawned task unwinds that task and nothing else: the runtime
/// keeps serving, the socket stays up, and the only casualty is whatever that
/// task was going to tell the client. A turn whose finish died half-way is
/// therefore indistinguishable from a turn whose end signal was lost — which is
/// the exact question the turn log exists to answer, so the panic itself has to
/// be in it. Its own lock, never the state lock: a panic while the state mutex is
/// held must not try to take it again.
fn panics() -> &'static std::sync::Mutex<Vec<String>> {
    static PANICS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    &PANICS
}

/// Record panic messages for [`Core::turn_log`]. Installed once, chained in front
/// of whatever hook was there (so the platform's own logging still happens).
pub(crate) fn install_panic_log() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(mut log) = panics().lock() {
                if log.len() >= 20 {
                    log.remove(0);
                }
                // The LOCATION names the innermost frame, which for a panic inside a
                // dependency is the dependency — not the caller that has to change. A
                // phone has no RUST_BACKTRACE to ask again, so capture the frames here
                // and keep the numbered ones (the call chain) on the same line.
                let mut message = info.to_string();
                let trace = std::backtrace::Backtrace::force_capture().to_string();
                let frames: Vec<&str> = trace
                    .lines()
                    .map(str::trim)
                    .filter(|line| {
                        line.chars()
                            .next()
                            .is_some_and(|first| first.is_ascii_digit())
                    })
                    .take(16)
                    .collect();
                if !frames.is_empty() {
                    message.push_str(" | ");
                    message.push_str(&frames.join(" < "));
                }
                log.push(message);
            }
            previous(info);
        }));
    });
}

/// Shape previously learned modes for `on_sessions_reply` without another set of
/// tag-filter walks. The map is mode -> ids, not id -> [id].
fn modes_for_rows(
    rows: &[Value],
    known: &HashMap<String, String>,
    goose: bool,
) -> serde_json::Map<String, Value> {
    let mut modes = serde_json::Map::new();
    if !goose {
        return modes;
    }
    for row in rows {
        let Some(id) = row.get("sessionId").and_then(Value::as_str) else {
            continue;
        };
        let Some(mode) = known.get(id) else {
            continue;
        };
        modes
            .entry(mode.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .expect("mode entry is an array")
            .push(Value::String(id.to_string()));
    }
    modes
}

/// Probe tag filtering once per connection using a read-only positive control.
/// Goose identity is not enough: an endpoint can accept `_meta.tags` and ignore
/// the filter, which must never turn every row into a dev chat.
async fn probe_tag_support(conn: &crate::spine::Conn, rows: &[Value]) -> bool {
    let Some(mut capabilities) = conn.server_capabilities() else {
        return false;
    };
    if !capabilities.supports_goose()
        || !capabilities.session_list
        || capabilities.tag_probe_attempted
    {
        return capabilities.supports_tags();
    }
    if !capabilities.claim_tag_probe() {
        return false;
    }
    // Publish the claim before awaiting so another intent cannot use tags while
    // the proof is still pending.
    conn.set_server_capabilities(capabilities.clone());
    let filter = [(
        crate::session::MODE_TAG_KEY.to_string(),
        crate::session::DEV_MODE.to_string(),
    )];
    let matched = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        walk_session_list(conn, &filter, true),
    )
    .await;
    let supported = matched.ok().flatten().is_some_and(|matched| {
        crate::session::strict_tag_subset(
            &crate::session::session_ids_from_values(rows),
            &crate::session::session_ids_from_values(&matched),
        )
    });
    conn.update_server_capabilities(|capabilities| {
        capabilities.finish_tag_probe(supported);
    });
    supported
}

/// Walk every page of `session/list` (a page is 50 rows, and the cursor is opaque).
/// `tags` filters server-side, which is the only way to READ a tag: this server
/// stores tags and filters on them but never returns one on a row.
///
/// `None` means "no complete answer" — a failed page (including a later page)
/// has to stay distinguishable from an empty list, or the drawer reads as
/// "every chat was deleted" and publishes a partial directory.
async fn walk_session_list(
    conn: &crate::spine::Conn,
    tags: &[(String, String)],
    goose: bool,
) -> Option<Vec<Value>> {
    if !conn
        .server_capabilities()
        .is_some_and(|caps| caps.session_list)
    {
        return None;
    }
    let mut rows: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    let mut complete = false;
    for _ in 0..crate::session::SESSION_LIST_MAX_PAGES {
        let reply = conn
            .rpc_async(
                "session/list",
                crate::spine::session_list_params_for_endpoint(
                    cursor.as_deref(),
                    tags,
                    goose,
                ),
            )
            .await
            .ok()?;
        if let Some(page) = reply.get("sessions").and_then(Value::as_array) {
            for row in page {
                // The cursor is (sort_at, id), so pages should not overlap — but a
                // session touched mid-walk can, and a duplicate row is worse than a
                // repeated id check.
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
    // A partial page walk is not an authoritative directory. In particular, a
    // failed later page must not publish only the sessions fetched so far.
    complete.then_some(rows)
}

fn project_session_ids_blocking(
    owner: Arc<dyn crate::session::ChatEndpoint>,
    project_id: String,
) -> Option<HashSet<String>> {
    let future = async move {
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            crate::session::project_session_ids(owner.as_ref(), &project_id),
        )
        .await
        .ok()
        .flatten()
    };
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => tokio::task::block_in_place(|| handle.block_on(future)),
        Err(_) => crate::roam::runtime().block_on(future),
    }
}

#[uniffi::export]
impl Core {
    /// Construct the core. The UI supplies its `CacheDir` (CONTRACT §7.4):
    /// every transcript/directory/tools cache file and the roam identity live
    /// under it. An empty string falls back to the platform data dir — on
    /// Android that resolves relative to the read-only process CWD, so the
    /// UI must pass a real absolute dir (context.filesDir).
    #[uniffi::constructor]
    pub fn new(listener: Box<dyn CoreListener>, cache_dir: String) -> Arc<Self> {
        install_panic_log();
        let listener: Arc<dyn CoreListener> = Arc::from(listener);
        let server_requests = crate::spine::register_fallback_server_request_listener({
            let listener = listener.clone();
            Arc::new(move |method: &str, owner: SessionOwner, request_id: String, params: Value| {
                if method != "elicitation/create" {
                    return;
                }
                let schema = params
                    .get("requestedSchema")
                    .cloned()
                    .unwrap_or(Value::Null)
                    .to_string();
                let session_id = crate::spine::elicitation_session_id(&owner, &params);
                listener.on_elicitation_request(ElicitationRequest {
                    request_id,
                    schema,
                    session_id,
                    owner,
                });
            })
        });
        // One hub for every session, main or roam. The display gate lives in
        // the hub, so a background chat can accumulate without painting.
        let active_peer_label = Arc::new(RwLock::new(None));
        let hub = crate::session::SessionHub::new(listener.clone());
        let cache_dir = if cache_dir.is_empty() {
            default_cache_dir()
        } else {
            PathBuf::from(cache_dir)
        };
        let core = Arc::new(Self {
            inner: Arc::new(CoreInner {
                listener,
                _server_requests: server_requests,
                image_rescale: std::sync::atomic::AtomicBool::new(true),
                features: std::sync::atomic::AtomicBool::new(true),
                grouse_tools: std::sync::atomic::AtomicBool::new(true),
                assistant: std::sync::atomic::AtomicBool::new(true),
                projects: std::sync::atomic::AtomicBool::new(false),
                project_tags: std::sync::atomic::AtomicBool::new(false),
                hub,
                cache: Arc::new(CacheStore::new(cache_dir)),
                endpoint_lock: Mutex::new(()),
                endpoint_transitioning: std::sync::atomic::AtomicBool::new(false),
                state: Mutex::new(CoreState {
                    run_summaries: true,
                    advisor: false,
                    session_modes: std::collections::HashMap::new(),
                    ..Default::default()
                }),
                conn: Mutex::new(None),
                pending_project: Mutex::new(None),
                conn_task: Mutex::new(None),
                peers: Mutex::new(Vec::new()),
                active_peer_label,
                self_ref: std::sync::OnceLock::new(),
                tasks_session: Mutex::new(None),
                hidden_generation: std::sync::atomic::AtomicU64::new(0),
                file_sessions: Mutex::new(HashMap::new()),
                tool_prefix: Mutex::new(HashMap::new()),
                thread_map: Mutex::new(std::collections::BTreeMap::new()),
                tasks_refresh_lock: tokio::sync::Mutex::new(()),
                last_notes: Mutex::new(std::collections::BTreeMap::new()),
                issue_rows: Mutex::new(std::collections::BTreeMap::new()),
            }),
        });
        let _ = core.inner.self_ref.set(Arc::downgrade(&core));
        core.inner
            ._server_requests
            .set_owner(Arc::as_ptr(&core) as usize);
        // Seed any legacy unscoped directory immediately. Endpoint-scoped
        // directories are seeded after the first endpoint is known (see
        // connect_with), so a foreign server's names and cwds are never used.
        core.seed_cached_directory();
        // Peer routing for the unstable shim (CONTRACT §6): resolve the peer
        // owning a `roam:<label>:<id>` session so session-bound RPCs reach it.
        let weak = Arc::downgrade(&core);
        crate::spine::register_peer_resolver(Arc::new(move |session_id: &str| {
            let core = weak.upgrade()?;
            let peers = core.inner.peers.lock();
            crate::roam::peer_for_session(&peers, session_id)
                .map(|peer: Arc<crate::roam::RoamPeer>| peer as Arc<dyn crate::spine::RpcConn>)
        }));
        // The unstable shim resolves the active chat (main or peer) through
        // this, so intents like steer never address the main wire by default.
        let weak = Arc::downgrade(&core);
        crate::spine::register_active_session_resolver(Arc::new(move || {
            weak.upgrade().and_then(|core| core.active_session_id())
        }));
        // The displayed chat's DISPLAY id (prefixed for a peer), which is what `route()`
        // matches — for connection-level questions about the chat on screen.
        let weak = Arc::downgrade(&core);
        crate::spine::register_displayed_resolver(Arc::new(move || {
            weak.upgrade().and_then(|core| core.inner.hub.displayed_key())
        }));
        // …and any live peer, so a roam-only client (no main wire at all) can still ask
        // connection-level questions — the provider inventory was the one that bit.
        let weak = Arc::downgrade(&core);
        crate::spine::register_any_peer_resolver(Arc::new(move || {
            let core = weak.upgrade()?;
            let peers = core.inner.peers.lock();
            peers
                .first()
                .map(|peer| peer.clone() as Arc<dyn crate::spine::RpcConn>)
        }));
        // …and by LABEL, for the few intents that must address ONE endpoint rather than
        // the chat on screen (a per-endpoint config read/write — the advisor model, gh #49).
        let weak = Arc::downgrade(&core);
        crate::spine::register_peer_label_resolver(Arc::new(move |label: &str| {
            let core = weak.upgrade()?;
            let peers = core.inner.peers.lock();
            crate::roam::peer_by_label(&peers, label)
                .map(|peer| peer as Arc<dyn crate::spine::RpcConn>)
        }));
        core
    }

    // -- intents (CONTRACT §3.1): fire-and-forget into the core's runtime. --

    /// Open the WebSocket, `initialize`, then new-or-resume per §4. Blocks
    /// (bounded) until the connection is ready or fails — the one blocking
    /// intent (INTERNAL.md threading model).
    pub fn connect(&self, config: ServerConfig) {
        let (_, ready_rx) = self.connect_impl(
            config.clone(),
            ConnectSpec::New {
                mode: None,
                recipe_id: config.initial_recipe_id.clone(),
                project_id: config.initial_project_id.clone(),
                // Cold start: the cached chat already painted stays on screen.
                display: false,
            },
            false,
            false,
        );
        self.wait_ready(ready_rx);
    }

    /// Connect and RESUME a specific session on the first handshake — the cold
    /// start when the app already knows which chat to show. Where `connect()`
    /// binds a throwaway `session/new` (which the deferred open then abandoned,
    /// littering the server's list with an empty "New Chat" on every reopen),
    /// this mints NO session: the target is bound directly via
    /// `ConnectSpec::Resume`. It replays `open_session`'s pre-connect preamble
    /// (paint the cached transcript now, decide suppression from freshness,
    /// pre-bind) so the cold chat still paints instantly and a fresh cache
    /// skips the wire replay — identical fast path, minus the orphan.
    pub fn connect_resume(&self, config: ServerConfig, session_id: String) {
        *self.inner.active_peer_label.write() = None;
        self.reset_chat_state(Some(&session_id));
        // `resolve_cwd` falls back to the LAST connect's folder, and on a first connect
        // there is none yet: with nothing cached for the chat it answered "", which goose
        // refuses ("cwd must be an absolute path"), so the open failed outright. This
        // connect's own folder is the same fallback, one call early.
        let cwd = match self.resolve_cwd(&session_id) {
            cwd if cwd.is_empty() => config.cwd.clone(),
            cwd => cwd,
        };
        let paint = self.plan_cache_paint(&session_id, false);
        let (suppress, merge) = (paint.suppress, paint.merge);
        // The cache is the rich item list (`docs/TRANSCRIPT_MODEL.md`), so a
        // paint keeps charts/apps/toolgroups intact. A fresh cache suppresses the
        // replay outright; a settled-but-stale one asks for a bounded tail that
        // merges into the paint; an incomplete one paints provisionally and
        // takes the full replay (see `plan_cache_paint`).
        let store = self.inner.hub.display(&session_id);
        match paint.items {
            Some(items) if suppress => store.replace_rich_cached(items, false),
            Some(items) if merge => store.replace_rich_for_merge(items),
            Some(items) => store.replace_rich_cached(items, true),
            None => store.clear(),
        };
        let (_, ready_rx) = self.connect_impl(
            config,
            ConnectSpec::Resume { session_id, cwd },
            suppress,
            merge,
        );
        self.wait_ready(ready_rx);
    }

    /// Bring the MAIN wire up and bind NOTHING.
    ///
    /// The reconnect for a client whose screen the main wire does not own: a
    /// chat carried by a roam peer, or a landing page with no chat open. The
    /// connection is fully usable — `session/list`, projects, My Day, the
    /// unstable shims — because none of them need a session; the first
    /// `open_session` binds one.
    ///
    /// `connect_resume` is the wrong call here and that is the whole point of
    /// this intent: resuming binds, binding makes the session the DISPLAYED one
    /// (`hub.display` + `replace_rich`), and the client's transcript is then
    /// repainted with a chat it never asked to see. Measured 2026-11-22 —
    /// "when I leave the app and reopen it, it always opens the last non-roam
    /// chat": coming back to the foreground reconnected the main wire, which
    /// resumed the last MAIN chat and replaced the roam chat on screen with it.
    pub fn connect_attach(&self, config: ServerConfig) {
        let (_, ready_rx) = self.connect_impl(config, ConnectSpec::Attach, false, false);
        self.wait_ready(ready_rx);
    }

    /// Explicit close: no reconnect (CONTRACT §3.1).
    pub fn disconnect(&self) {
        {
            let mut state = self.inner.state.lock();
            state.user_disconnect = true;
            state.reconnect_gen += 1;
            // A main-wire turn that was in flight is gone with the wire: its
            // store is no longer a settled copy of the server's transcript.
            // Roam peers have their own connections and survive this.
            let dropped: Vec<String> = state
                .in_flight
                .iter()
                .filter(|key| !key.starts_with(crate::session::ROAM_PREFIX))
                .cloned()
                .collect();
            for key in dropped {
                state.in_flight.remove(&key);
                state.incomplete.insert(key);
            }
            state.sync_stamps.clear();
            state.touched_during_turn.clear();
            state.resync_ticks = 0;
        }
        crate::spine::set_current_conn(None);
        if let Some(conn) = self.inner.conn.lock().take() {
            conn.shutdown();
        }
        if let Some(task) = self.inner.conn_task.lock().take() {
            drop(task); // the task ends after the graceful close
        }
        self.emit_status(ConnectionStatus::Disconnected);
        if let Some(store) = self.store() {
            store.clear();
        }
        self.inner.hub.clear_display();
    }

    /// The goose project that holds the assistant's own conversations (one chat per
    /// thread label). A client creating a thread chat passes this as `new_session`'s
    /// `project_id`: the session then inherits the project's instructions, which is
    /// where the assistant persona lives, and is hidden from every chat list here.
    ///
    /// Exposed rather than duplicated so a client cannot drift from the rule the core
    /// filters on — the value and the filtering are the same decision.
    pub fn assistant_project(&self) -> String {
        crate::session::ASSISTANT_PROJECT.to_string()
    }

    /// Open `label`'s own conversation, creating it if this is the first time
    /// (CONTRACT §3.6).
    ///
    /// The MAPPING lives on the server (`thread_sessions`), so this is the only way a
    /// client should open a thread: two devices that each minted their own session
    /// forked the conversation (2026-11-01: "Thread: Global entry" twice, 82 and 99
    /// messages). A client that has never refreshed still works — the create path is
    /// here, not in the UI.
    pub fn open_thread(&self, label: String) {
        if !self.assistant_wanted() {
            return;
        }
        let label = label.trim().to_string();
        if label.is_empty() {
            return;
        }
        let title = crate::tasks::thread_title(&label);
        let tags = crate::my_day::area_tags(&label);
        self.open_conversation(label, title, tags);
    }

    /// Open one board item's own chat (an ISSUE chat), creating it the first time.
    ///
    /// It lives in the same label -> conversation map as an area chat, under
    /// `issue-<id>`, and is answered the same way (`on_thread_ready`). It opens with the
    /// item's own context: a header naming the item and the tools that act on it, then
    /// the item's note. An id the last refresh did not hold still opens, with only the
    /// id to go on.
    pub fn open_issue(&self, item_id: String) {
        if !self.assistant_wanted() {
            return;
        }
        let id = item_id.trim().to_string();
        if id.is_empty() {
            return;
        }
        let row = self.inner.issue_rows.lock().get(&id).cloned().unwrap_or(crate::tasks::IssueRow {
            id: id.clone(),
            title: id.clone(),
            thread: String::new(),
            note: id.clone(),
        });
        let label = crate::tasks::issue_label(&id);
        self.inner
            .last_notes
            .lock()
            .insert(label.clone(), crate::tasks::issue_notes(&row));
        let title = crate::tasks::issue_title(&row.title);
        let tags = crate::my_day::issue_tags(&row);
        self.open_conversation(label, title, tags);
    }

    /// The + box: create a board item from `text`, then open its issue chat. The client
    /// sends `text` as the chat's first message once it opens (`on_thread_ready` with an
    /// `issue-` label), and the issue chat's context tells the model to file it.
    pub fn new_issue(&self, text: String) {
        if !self.assistant_wanted() {
            return;
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            let reply = this
                .tasks_call(|wire| crate::tasks::new_item_params(wire, &text))
                .await;
            let id = match reply.as_deref().map(crate::tasks::created_item_id) {
                Ok(Some(id)) => id,
                Ok(None) => return this.alert("New: the server did not say which item it made"),
                Err(e) => return this.alert(format!("New: could not add it ({e})")),
            };
            this.tasks_refresh_now().await;
            this.open_issue(id);
        });
    }

    /// The thread label of the conversation on screen, when it IS a thread chat.
    ///
    /// Read from the SAME map the open uses, so a client never has to keep a private
    /// copy to know which area it is looking at.
    pub fn current_thread_label(&self) -> String {
        if !self.features() || !self.assistant_stack() {
            return String::new();
        }
        let Some(current) = self.inner.hub.displayed_key() else { return String::new() };
        for (label, id) in self.inner.thread_map.lock().iter() {
            if crate::session::display_id(None, id) == current {
                return label.clone();
            }
        }
        String::new()
    }

    /// Session IDs from the latest server-derived directory for a project.
    /// `project-index.json` is only a compatibility/version hint; it is never
    /// used to authorize instruction fan-out or to invent missing sessions.
    pub fn project_sessions(&self, project_id: String) -> Vec<String> {
        if !self.projects_enabled() || !self.features() || !self.grouse_tools_enabled() {
            return Vec::new();
        }
        let project_id = project_id.trim().to_string();
        if project_id.is_empty() {
            return Vec::new();
        }
        let mut endpoints: Vec<(Arc<dyn crate::session::ChatEndpoint>, Option<String>)> = Vec::new();
        if let Some(conn) = self.inner.conn.lock().clone() {
            endpoints.push((conn, None));
        }
        for peer in self.inner.peers.lock().clone() {
            let label = peer.label().to_string();
            endpoints.push((peer, Some(label)));
        }
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for (owner, label) in endpoints {
            let Some(members) = project_session_ids_blocking(owner, project_id.clone()) else {
                continue;
            };
            for member in members {
                let display = crate::session::display_id(label.as_deref(), &member);
                if seen.insert(display.clone()) {
                    ids.push(display);
                }
            }
        }
        ids
    }

    /// Apply the current Grouse-owned instructions to one confirmed tag-only
    /// project session. Server-side association proof keeps legacy Goose project
    /// injection from being duplicated; the local index is only a version hint.
    pub fn apply_project_instructions(&self, session_id: String, project_id: String) {
        if !self.projects_enabled() || !self.grouse_tools_wanted() {
            self.note("project instructions refused — projects or grouse-tools is disabled");
            return;
        }
        if project_id.trim().is_empty() {
            self.note("project instructions refused — project id is empty");
            return;
        }
        let Some(owner) = self.owner_for(&session_id) else {
            self.note("project instructions refused — no owning connection");
            return;
        };
        if !owner.supports_goose() {
            self.note("project instructions refused — endpoint has no Goose support");
            return;
        }
        let host_key = crate::hidden::file_host_key(owner.as_ref(), &session_id);
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            let drop_hidden = |core: &Core| {
                core.inner.file_sessions.lock().remove(&host_key);
                core.hidden_failed(&format!("file:{host_key}"));
            };
            let wire_session_id = owner.wire_id(&session_id);
            if !crate::session::confirm_project_association(
                owner.as_ref(),
                &wire_session_id,
                &project_id,
            )
            .await
            {
                this.note("project instructions refused — server did not confirm the tag association");
                return;
            }
            // Client-initiated tool calls require auto mode. Read through the
            // same hidden host as attachments, never through the visible chat.
            let hidden = match this.file_wire(&owner, &session_id).await {
                Ok(wire) => wire,
                Err(error) => {
                    // file_wire already records creation failures and backoff.
                    eprintln!("grouse-core: project host failed: {error}");
                    return;
                }
            };
            let read = crate::grouse_tools::params(
                &hidden,
                crate::grouse_tools::ToolGroup::Projects,
                "project_instructions_read",
                json!({"projectId": project_id.clone()}),
            );
            let reply = match crate::session::request(
                owner.as_ref(),
                "_goose/unstable/tools/call",
                read,
            )
            .await
            {
                Ok(reply) => reply,
                Err(error) => {
                    drop_hidden(&this);
                    eprintln!("grouse-core: project instructions read failed: {error}");
                    return;
                }
            };
            if crate::tasks::is_error(&reply) {
                // Expected tool failures (CAS conflicts and denied projects)
                // must not evict the shared hidden host or start its backoff.
                eprintln!(
                    "grouse-core: project instructions read failed: {}",
                    crate::tasks::content_text(&reply)
                );
                return;
            }
            let Some((content, version)) = crate::spine::Conn::project_instruction_update(&reply)
            else {
                eprintln!("grouse-core: project instructions read returned no JSON payload");
                return;
            };
            let prompt = crate::session::project_prompt_text(
                owner.as_ref(),
                &project_id,
                &content,
            )
            .await;
            let set = json!({
                "sessionId": session_id,
                "mode": "append",
                "key": "grouse.project-instructions",
                "text": prompt,
            });
            if let Err(error) = crate::session::request(
                owner.as_ref(),
                "_goose/unstable/session/system-prompt/set",
                set,
            )
            .await
            {
                eprintln!("grouse-core: project instructions apply failed: {error}");
                return;
            }
            let _ = this.inner.cache.put_project_assignment(
                &session_id,
                ProjectAssignment {
                    project_id,
                    instruction_version: version.map(|version| version.to_string()),
                },
            );
        });
    }

    /// `session/new` with `_meta.client` + cwd; replaces the current wire.
    /// `recipe_id` starts a recipe session; `project_id` files the chat under a
    /// project at creation. Legacy clients use `_meta.projectId`; the opt-in
    /// project-memory path uses the tag and applies its own instructions instead.
    /// When a Ready wire with the same host/port/key already
    /// exists, reuse it live — no `old.shutdown()` race. Only falls back to a
    /// full reconnect when the wire is down or the server identity changed.
    pub fn new_session(&self, recipe_id: Option<String>, project_id: Option<String>) {
        self.new_session_with_mode(recipe_id, project_id, None);
    }

    pub(crate) fn record_project_assignment(
        &self,
        session_id: String,
        project_id: Option<String>,
    ) {
        let project_id = project_id
            .as_deref()
            .map(str::trim)
            .filter(|project| !project.is_empty());
        if project_id.is_none()
            || !self.projects_enabled()
            || !self.features()
            || !self.grouse_tools_enabled()
        {
            // A move made while the opt-in path is off must not leave a stale
            // association that injects old instructions after it is re-enabled.
            let _ = self.inner.cache.remove_project_assignment(&session_id);
            return;
        }
        let project_id = project_id.expect("checked above");
        let previous = self.inner.cache.project_assignment(&session_id);
        let instruction_version = {
            let conn = self.inner.conn.lock();
            let active = conn.as_ref().and_then(|conn| conn.active_session_id());
            if active.as_deref() == Some(session_id.as_str()) {
                conn.as_ref()
                    .and_then(|conn| conn.project_instruction_version())
                    .map(|version| version.to_string())
            } else {
                previous
                    .filter(|assignment| assignment.project_id == project_id)
                    .and_then(|assignment| assignment.instruction_version)
            }
        };
        let _ = self.inner.cache.put_project_assignment(
            &session_id,
            ProjectAssignment {
                project_id: project_id.to_string(),
                instruction_version,
            },
        );
    }

    /// A chat started in a mode (`dev`; `chat` is the default). The mode rides `_meta.tags` on
    /// `session/new`: the server stores it, filters on it, and never returns it, so
    /// creation is the only moment it can be written until upstream adds a mutation.
    pub fn new_session_with_mode(
        &self,
        recipe_id: Option<String>,
        project_id: Option<String>,
        mode: Option<String>,
    ) {
        *self.inner.active_peer_label.write() = None;
        self.reset_chat_state(None);
        if let Some(store) = self.store() {
            store.clear();
        }
        self.inner.hub.clear_display();
        let config = self.inner.state.lock().last_config.clone();
        let gen = self.inner.state.lock().conn_gen;
        let Some(config) = config else { return };
        // Live reuse: same host/port/key, already Ready — session/new on the
        // existing wire. This is the project-creation path
        // (createProject → newChatInProject) and every "new chat".
        if let Some(conn) = self.inner.conn.lock().clone() {
            if conn.is_ready() && conn.config_matches(&config) && conn.generation() == gen {
                let this = self.clone();
                let cfg = config.clone();
                let rid = recipe_id.clone();
                let pid = project_id.clone();
                let md = mode.clone();
                crate::roam::runtime().spawn(async move {
                    match conn
                        .live_new_session_async(rid.clone(), pid.clone(), md.clone())
                        .await
                    {
                        Ok(session_id) => {
                            if !this.live_completion_current(gen) {
                                return;
                            }
                            this.record_project_assignment(session_id.clone(), pid.clone());
                            // The connection records the creation mode only when
                            // the tag was actually written; an unproven endpoint
                            // stays unknown rather than borrowing the request.
                            this.save_cache();
                            this.probe_stamp();
                            // This bind never goes through a handshake, so no
                            // status hook will announce it. Clear any stale
                            // handshake watch first, then emit the successful
                            // open ONCE here — the store was already cleared
                            // and bound by `live_new_session_async` above, so
                            // the paint precedes the event and Ready.
                            this.clear_open_watch_for(gen);
                            let display =
                                crate::session::display_id(None, &session_id);
                            if !this.live_completion_current(gen) {
                                return;
                            }
                            this.on_session_opened(display);
                            // Live reuse doesn't go through the handshake's
                            // on_ready → on_conn_status(Ready) path, so the UI
                            // would stay in `connecting`/`Loading 0` forever.
                            // Emit Ready to drive `live=true`/`connecting=false`.
                            this.on_conn_status_from(Some(gen), ConnectionStatus::Ready);
                        }
                        Err(_) => {
                            let _ = this.connect_impl(
                                cfg,
                                ConnectSpec::New {
                                    recipe_id: rid,
                                    project_id: pid,
                                    mode: md,
                                    display: true,
                                },
                                false,
                                false,
                            );
                        }
                    }
                });
                return;
            }
        }
        let (_, _rx) = self.connect_impl(
            config,
            ConnectSpec::New {
                recipe_id,
                project_id,
                mode,
                display: true,
            },
            false,
            false,
        );
    }

    /// Open a chat, on EITHER wire.
    ///
    /// A roam chat is addressed by its `roam:<label>:<id>` id — the same prefix
    /// [`Self::peer_for_session`] resolves for `refresh_session` and the unstable
    /// calls — so this is the one open intent: the core decides the owner from the
    /// id, and a client never has to know whether the chat it is showing lives here
    /// or on a peer.
    ///
    /// It did not, and the cost was a second entry point with its own copy of the
    /// open logic: the desktop's `openRoamSession` drifted — it was the one open path
    /// that stayed synchronous on the UI thread and never reported a paint
    /// (2026-11-20). Two intents that mean the same thing will always drift; one
    /// intent cannot.
    ///
    /// `session/load` with the session's real cwd (resolved: cache → probe →
    /// session/list, never guessed); a fresh cached transcript renders instantly,
    /// otherwise the load replays it.
    pub fn open_session(&self, session_id: String) {
        if let Some(label) = self.peer_for_session(&session_id).map(|p| p.label().to_string()) {
            self.open_on_peer(&label, session_id);
            return;
        }
        self.open_session_inner(session_id, false);
    }

    /// Reload `session_id`.
    ///
    /// [`RefreshMode::Full`] forces a full `session/load` replay, ignoring cache
    /// freshness, and rebuilds the transcript from the server — the escape hatch
    /// for a local view that has drifted (a turn that dropped mid-stream left a
    /// truncated store, and the cache on disk may match it). It never suppresses
    /// and never bounded-tail-merges: the cached window is painted provisionally
    /// and the full replay replaces it.
    ///
    /// [`RefreshMode::Quick`] is the same open without the force: a settled,
    /// current cache suppresses the replay, a settled-but-stale one merges a
    /// bounded tail, and an INCOMPLETE store (a turn in flight, or a wire that
    /// dropped mid-turn — whose cache carries an empty stamp by construction)
    /// still takes the full replay. Either way the replay is ingested silently
    /// and ends in one windowed paint (grouse#18).
    pub fn refresh_session(&self, session_id: String, mode: RefreshMode) {
        let force = matches!(mode, RefreshMode::Full);
        if force {
            // ONE reload at a time. A second command while the replay is in
            // flight would clear the store again mid-rebuild and restart the
            // bar, so it is dropped — the running reload already fetches
            // everything the newer one would have.
            let replay_busy = {
                let state = self.inner.state.lock();
                state.opening.contains_key(&session_id)
                    || state.replaying.contains(&session_id)
                    || state.replay_admission_hold.contains(&session_id)
                    || state
                        .backfill
                        .get(&session_id)
                        .is_some_and(|b| b.page.is_some())
            };
            if replay_busy {
                self.queue_open(session_id.clone(), true);
                return;
            }
            // A turn in flight is the ONE case a reload cannot improve on: goose
            // persists a message when it finishes, so the server's copy cannot
            // contain the reply being streamed, and clearing the store here would
            // throw away the only copy of it. The live store is repainted as-is
            // (open_session_inner / the peer's load_session take it from here).
            // (A turn that runs on another connection streams nothing here, so
            // it is reloaded like any other chat: `turn_streams_here`.)
            let live_turn = self.turn_streams_here(&session_id);
            if live_turn {
                self.note(format!(
                    "refresh {session_id}: turn in flight — keeping the live store, not rebuilding"
                ));
            }
            // Do not delete the cache or clear the store before I/O. The forced
            // paint is provisional and the replay snapshot must be able to
            // restore the exact old view if this load fails or is cancelled.
        }
        // A peer owns its own wire and cache; the same intent must reach it
        // instead of clearing the display owner and loading on the main wire
        // (which does not own `roam:<label>:<id>`).
        if let Some(peer) = self.peer_for_session(&session_id) {
            if !peer.claim_open(&session_id) {
                self.queue_open(session_id.clone(), force);
                return;
            }
            *self.inner.active_peer_label.write() = Some(peer.label().to_string());
            self.inner.hub.display(&session_id);
            peer.open_session_with(session_id, String::new(), force);
            return;
        }
        self.open_session_inner(session_id, force);
    }

    fn open_session_inner(&self, session_id: String, force_replay: bool) {
        if self.endpoint_transition_blocks(&session_id) {
            self.endpoint_change_open_failed(&session_id);
            return;
        }
        // A second open must not reset the store or paint a new plan while the
        // first replay/page owns this session's notification stream. Live-turn
        // reopens are deliberately different: they bind locally and keep the
        // stream, so only replay/page state blocks here.
        let replay_busy = {
            let state = self.inner.state.lock();
            state.opening.contains_key(&session_id)
                || state.replaying.contains(&session_id)
                || state.replay_admission_hold.contains(&session_id)
                || state
                    .backfill
                    .get(&session_id)
                    .is_some_and(|b| b.page.is_some())
        };
        if replay_busy {
            self.note(format!(
                "open {session_id}: queued while a replay/page owns the session"
            ));
            self.queue_open(session_id.clone(), force_replay);
            return;
        }
        let Some(token) = self.claim_open(&session_id) else {
            self.note(format!(
                "open {session_id}: queued while another open owns the session"
            ));
            self.queue_open(session_id.clone(), force_replay);
            return;
        };
        // The guard is moved into whichever async load/ready path owns the
        // rest of this open. Early returns release it immediately.
        let mut open_guard = Some(OpenGuard {
            core: self.clone(),
            key: session_id.clone(),
            token,
        });
        if !force_replay {
            self.inner
                .state
                .lock()
                .pending_cache_invalidation
                .remove(&session_id);
        }
        *self.inner.active_peer_label.write() = None;
        self.reset_chat_state(Some(&session_id));
        // Move the chat-event gate BEFORE anything that can block. Everything
        // below this line runs before the connection rebinds the gate itself, and
        // `resolve_cwd` is the expensive part of "everything below" — so without
        // this the previous chat keeps winning the gate for the duration of a
        // round trip and its streaming lands in the chat the user just opened.
        // See spine::RpcConn::prebind_session.
        if let Some(conn) = self.inner.conn.lock().clone() {
            conn.prebind_session(&session_id);
        }
        // ALWAYS paint the cached transcript instantly — never clear it and wait
        // on the wire. Three cases:
        //  - a SETTLED, fresh cache is authoritative: suppress the replay;
        //  - a SETTLED, stale cache paints and merges a bounded tail;
        //  - an INCOMPLETE cache (or a forced refresh) paints PROVISIONAL, so the
        //    first real row of the full replay drops it wholesale and rebuilds.
        // The incomplete case is the one that used to corrupt: a mid-stream drop
        // left a truncated store, the bounded-tail merge anchored onto it, and
        // each reopen re-saved a different wrong subset.
        let store = self.inner.hub.display(&session_id);
        // A session with a TURN IN FLIGHT is the one case where the server cannot
        // be the truth: goose persists a message only when it finishes, so the
        // replay cannot contain the reply being streamed — and the replay's own
        // supersede/`reset` deletes the rows we already hold (2026-11-21: switch
        // away mid-reply, come back, the reply is gone or restarts mid-sentence).
        // So the live store is painted back to the newly displayed client and the
        // wire is only asked to bind.
        let live_turn = self.turn_streams_here(&session_id);
        let paint = if live_turn {
            self.note(format!(
                "open {session_id}: turn in flight — painting the live store, binding only"
            ));
            store.repaint_window();
            crate::session::PaintPlan::bind_only()
        } else {
            self.plan_cache_paint(&session_id, force_replay)
        };
        let (suppress, merge) = (paint.suppress, paint.merge);
        // A live turn's load is BIND-ONLY: the wire adopts the session but
        // discards the replay, which cannot contain the streamed reply. It is
        // not an open the UI should treat as settled, on either wire.
        let bind_only = paint.keep;
        if !bind_only {
            store.capture_replay_snapshot();
        }
        crate::session::apply_paint(&store, &paint);
        // AFTER the paint: a chat whose folder this process has not been told
        // (one it created itself, before the next relist) costs a `session/info`
        // round trip here, and the cached rows used to wait behind it — 0.75 s
        // on a good link before the first row of a chat that was fully cached.
        let cwd = self.resolve_cwd(&session_id);
        let config = self.inner.state.lock().last_config.clone();
        let gen = self.inner.state.lock().conn_gen;
        let Some(config) = config else {
            self.inner
                .state
                .lock()
                .pending_cache_invalidation
                .remove(&session_id);
            store.discard_replay_snapshot();
            // No connection configuration has ever been installed in this
            // process, so there is nothing to load the session over. The client
            // has ALREADY moved its screen to this session (and cleared its
            // rows) by the time it calls this, so returning silently leaves it
            // parked on a blank chat forever with no error to show (grouse#19).
            self.on_session_open_failed(
                session_id,
                "not connected: no server configuration yet".to_string(),
            );
            return;
        };
        let cache_claim = if force_replay && !live_turn {
            session::DispatchHost::arm_cache_invalidation(self, &session_id)
        } else {
            CacheInvalidationClaim::default()
        };
        if force_replay
            && !live_turn
            && (cache_claim.token == 0
                || self.endpoint_transition_blocks(&session_id)
                || !self.cache_claim_is_current(&session_id, &cache_claim))
        {
            session::DispatchHost::cache_invalidation_claim(
                self,
                &session_id,
                false,
                cache_claim.clone(),
            );
            self.endpoint_change_open_failed(&session_id);
            return;
        }
        // Live reuse: same host/port/key, already Ready — session/load on the
        // existing wire. Avoids the `old.shutdown()` churn that made every
        // session switch a full reconnect.
        if let Some(conn) = self.inner.conn.lock().clone() {
            if conn.is_ready() && conn.config_matches(&config) && conn.generation() == gen {
                let this = self.clone();
                let sid = session_id.clone();
                let c = cwd.clone();
                if bind_only {
                    // A turn is STREAMED into this store over THIS connection,
                    // so the wire is already attached to the session and its
                    // updates already route here. A `session/load` would replay
                    // rows the store already holds — and, worse, the load opens
                    // a suppression window over the session for as long as it
                    // runs, dropping every LIVE chunk that arrives in it (gh#111:
                    // a chat reopened mid-turn lost the CoT, tool rows and reply
                    // tail streamed during that window). Bind locally instead:
                    // the session id moves, the chat's own config comes back,
                    // and the live stream keeps painting.
                    let guard = open_guard.take().expect("open guard");
                    crate::roam::runtime().spawn(async move {
                        let _open_guard = guard;
                        if !this.live_completion_current(gen) {
                            return;
                        }
                        this.clear_open_watch_for(gen);
                        conn.bind_session(&sid);
                        this.emit_session_config(&sid);
                        this.announce_live_bind(&sid, true, Some(gen));
                        this.on_conn_status_from(Some(gen), ConnectionStatus::Ready);
                    });
                    return;
                }
                let guard = open_guard.take().expect("open guard");
                crate::roam::runtime().spawn(async move {
                    let _open_guard = guard;
                    // No handshake is involved, so drop any watch from this
                    // generation: a later Ready must not announce this bind a
                    // second time (or announce one that failed).
                    this.clear_open_watch_for(gen);
                    if let Err(error) = conn
                        .live_load_session_async(
                            sid.clone(),
                            c.clone(),
                            suppress,
                            merge,
                            cache_claim.clone(),
                        )
                        .await
                    {
                        // The live wire refused the load. Do NOT bind a
                        // substitute session: the client asked for THIS one, and
                        // a fresh empty session silently becoming the active
                        // chat is the "tapped a thread, got a blank one" defect
                        // (grouse#19). Report it and leave the wire as it is —
                        // the client retries with `open_session`, or starts a
                        // fresh chat explicitly with `new_session`.
                        this.on_session_open_failed_for_gen(
                            sid,
                            format!("session/load failed: {error}"),
                            gen,
                            Some(_open_guard.token),
                        );
                        return;
                    }
                    if !this.live_completion_current(gen) {
                        session::DispatchHost::cache_invalidation_claim(
                            &this,
                            &sid,
                            false,
                            cache_claim.clone(),
                        );
                        return;
                    }
                    // `sid` is already a DISPLAY id here: roam sessions
                    // returned from `open_session` took the peer branch.
                    this.announce_live_bind(&sid, bind_only, Some(gen));
                    // Live reuse doesn't go through the handshake's
                    // on_ready → on_conn_status(Ready) path, so without this
                    // the UI stayed in `Loading…` (replayActive never
                    // finalized) and queued prompts never flushed. This
                    // Ready used to arrive indirectly from a spurious
                    // resync replay of the session we just loaded.
                    this.on_conn_status_from(Some(gen), ConnectionStatus::Ready);
                });
                return;
            }
        }
        let (_, rx) = self.connect_impl_with_claim(
            config,
            ConnectSpec::Resume { session_id, cwd },
            suppress,
            merge,
            cache_claim,
        );
        if bind_only {
            // A full reconnect cannot carry a live-turn load, but it MUST NOT
            // report an open either: nothing settled, and the streamed reply
            // is still the only complete copy of this chat.
            let gen = self.inner.state.lock().conn_gen;
            self.clear_open_watch_for(gen);
        }
        // Hold the open claim until this connection reports ready or fails.
        // `on_connection_ended` also cancels it by generation if the ready
        // receiver is never answered.
        let guard = open_guard.take().expect("open guard");
        crate::roam::runtime().spawn(async move {
            let _open_guard = guard;
            let _ = rx.await;
        });
    }

    /// Render the cached transcript for a session WITHOUT connecting (cold
    /// start: the UI shows the conversation instantly while the connection
    /// establishes, instead of "Connecting…" over an empty transcript). Emits
    /// the same `Clear` the open path would; the later open is a no-op when
    /// the cache is fresh.
    pub fn load_cached_transcript(&self, session_id: String) {
        let store = self.inner.hub.display(&session_id);
        self.paint_saved(&store, &session_id);
    }

    /// Persist every open transcript NOW: the main session's and each roam
    /// peer's.
    ///
    /// The UI calls this when the app leaves the foreground. Nothing else
    /// guarantees a write before the process dies — the main session saves on
    /// ready and at the end of a turn, and a peer saves when its session is
    /// closed or switched away from, so a chat that was simply left open when
    /// Android reclaimed the process was never written.
    pub fn flush_caches(&self) {
        self.save_cache();
        let peers = self.inner.peers.lock().clone();
        for peer in peers {
            peer.save_open_transcript();
        }
    }

    /// Refresh `session/list` (reply → `on_sessions`).
    ///
    /// Every page is fetched, in order: one page is 50 rows sorted by last message, and
    /// this box's Assistant thread chats plus its hourly scheduled runs fill that page by
    /// themselves — so a project's own conversations fell off the bottom and a client that
    /// groups by project drew one row where there used to be five ("the Media project only
    /// shows Games", 2026-11-08). goose has always answered with `nextCursor`; nothing was
    /// following it.
    pub fn list_sessions(&self) {
        // Every peer re-lists too: this is the clients' sidebar refresh (drawer open,
        // reconnect, after a mutation), and a peer's list used to be fetched only at
        // its handshake or its own mutations — so a roam chat you had just talked in
        // never moved up and the list showed the order from the last handshake
        // (gh#145). A peer's re-list lands as `on_roam_sessions`, the same event its
        // handshake emits. Runs before the main-conn guard: a roam-only client (no
        // main wire) still refreshes its peers.
        let peers = self.inner.peers.lock().clone();
        for peer in peers {
            peer.relist();
        }
        let Some(conn) = self.inner.conn.lock().clone() else {
            return;
        };
        // Capture identity and capability vocabulary with the connection. The
        // connection generation is set before it becomes visible in Core, so a
        // handle observed during a transition cannot be mistaken for the new
        // endpoint's generation.
        let gen = conn.generation();
        if self.inner.state.lock().conn_gen != gen {
            return;
        }
        let goose = conn.supports_goose();
        if !conn
            .server_capabilities()
            .is_some_and(|caps| caps.session_list)
        {
            // No history capability: show an empty sidebar rather than calling
            // session/list or leaving stale rows looking authoritative.
            self.on_sessions_reply_for_gen(json!({ "sessions": [] }), gen, goose);
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            let Some(rows) = walk_session_list(&conn, &[], goose).await else {
                return;
            };
            if core.inner.state.lock().conn_gen != gen || conn.generation() != gen {
                return;
            }
            // A mode is a TAG, and this server writes tags and filters on them but
            // never returns one, so the only truthful read is to ask which sessions
            // carry each value. Two extra walks on a refresh, none on anything else —
            // and only when there is a list to decorate.
            //
            // A plain ACP endpoint has no tag filtering: skip the per-mode walks
            // entirely rather than sending `session/list` calls with a `_meta.tags`
            // filter the server does not understand.
            let mut modes = serde_json::Map::new();
            let mut tags_supported = false;
            if goose && !rows.is_empty() {
                tags_supported = probe_tag_support(&conn, &rows).await;
                if core.inner.state.lock().conn_gen != gen || conn.generation() != gen {
                    return;
                }
                if tags_supported {
                    let mut complete = true;
                    for value in crate::session::MODE_VALUES
                        .iter()
                        .filter(|value| **value != crate::session::DEFAULT_MODE)
                    {
                        if core.inner.state.lock().conn_gen != gen {
                            return;
                        }
                        let filter = [(
                            crate::session::MODE_TAG_KEY.to_string(),
                            (**value).to_string(),
                        )];
                        let Some(matched) = walk_session_list(&conn, &filter, goose).await else {
                            // A failed walk is not evidence that the remaining
                            // rows are chat. Keep any positive claims, but leave
                            // every unclaimed row unknown.
                            complete = false;
                            break;
                        };
                        if core.inner.state.lock().conn_gen != gen || conn.generation() != gen {
                            return;
                        }
                        let ids: Vec<Value> = matched
                            .iter()
                            .filter_map(|row| row.get("sessionId").cloned())
                            .collect();
                        modes.insert((**value).to_string(), Value::Array(ids));
                    }
                    if complete {
                        // With every non-default mode walked successfully, the
                        // complement is genuinely the default chat mode. Without
                        // that proof, do not manufacture a chat mode.
                        let claimed: HashSet<String> = modes
                            .values()
                            .filter_map(Value::as_array)
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                        let chat: Vec<Value> = rows
                            .iter()
                            .filter_map(|row| row.get("sessionId").and_then(Value::as_str))
                            .filter(|id| !claimed.contains(*id))
                            .map(|id| Value::String(id.to_string()))
                            .collect();
                        modes.insert(crate::session::DEFAULT_MODE.to_string(), Value::Array(chat));
                    }
                }
            }
            let project_claims = if conn.project_tags() && tags_supported {
                let all_ids = crate::session::session_ids_from_values(&rows);
                crate::session::project_tag_claims(&*conn, &all_ids).await
            } else {
                crate::session::ProjectTagClaims::new()
            };
            if core.inner.state.lock().conn_gen != gen || conn.generation() != gen {
                return;
            }
            let project_tags = crate::session::project_claims_by_session(&project_claims);
            core.on_sessions_reply_for_gen(
                json!({ "sessions": rows, "modes": modes, "projectTags": project_tags }),
                gen,
                goose,
            );
        });
    }

    /// Send a prompt (text/image/resource blocks). Routes by `expect.session_id`
    /// (fallback: the displayed session), queues per session until that chat's
    /// owner can accept it. A turn in another chat never blocks this one.
    pub fn send_prompt(&self, prompt: Prompt, expect: Option<SendExpect>) {
        self.send_prompt_inner(prompt, Vec::new(), expect);
    }

    /// The reader has spoken in `key`: everything the advisor is still working on
    /// for that chat is now advice about a turn they have left behind.
    ///
    /// Three things go, all of them silently to the reader and noisily to the
    /// turn log: the notes it was holding for the agent to answer, the review
    /// call still running (cancelled on its hidden session), and a follow-up turn
    /// already on the wire (cancelled, so it cannot answer beside this message).
    /// The epoch is bumped for the one case none of those cover — a review that
    /// has not reached its model call yet.
    fn supersede_advisor(&self, key: &str) {
        let (held, review, follow_up, pending) = {
            let mut state = self.inner.state.lock();
            *state.advisor_epoch.entry(key.to_string()).or_insert(0) += 1;
            (
                state.advisor_notes.remove(key).map_or(0, |notes| notes.len()),
                state.advisor_review.remove(key),
                state.advisor_followup.contains(key) && state.in_flight.contains(key),
                state.advisor_pending.remove(key).is_some(),
            )
        };
        if pending {
            self.note(format!(
                "advisor {key}: superseded by the reader — dropped the pending resync"
            ));
        }
        if let Some((owner, wire)) = review {
            let _ = owner.notify("session/cancel", json!({ "sessionId": wire }));
        }
        if follow_up {
            if let Some(owner) = self.owner_for(key) {
                let _ = owner.notify("session/cancel", json!({ "sessionId": owner.wire_id(key) }));
            }
        }
        if held > 0 || follow_up {
            self.note(format!(
                "advisor {key}: superseded by the reader — dropped {held} held note(s){}",
                if follow_up { ", cancelled its follow-up turn" } else { "" }
            ));
        }
    }

    /// The single funnel both public send entry points go through.
    fn send_prompt_inner(
        &self,
        prompt: Prompt,
        files: Vec<crate::attachments::UploadedFile>,
        expect: Option<SendExpect>,
    ) {
        // The prompt names its chat. The UI sends only for the chat it shows,
        // but a queue drain may target a background chat — routing by `expect`
        // is what lets one chat's turn proceed while another waits.
        let Some(target) = expect
            .as_ref()
            .map(|exp| exp.session_id.clone())
            .or_else(|| self.active_session_id())
        else {
            self.queue_prompt(prompt, files, expect);
            return;
        };
        // An id the core has never opened is a stale UI reference, not a
        // background chat: drop it instead of prompting an unrelated session.
        if self.active_session_id().as_deref() != Some(target.as_str())
            && !self.inner.hub.has_store(&target)
        {
            eprintln!("grouse-core: send_prompt rejected — unknown session");
            return;
        }
        // Grouse-local slash commands never reach goose: `/advisor` reviews the
        // LAST completed turn on demand. Handled here — before `supersede_advisor`,
        // which would otherwise cancel the very review being asked for.
        if crate::hidden::is_advisor_command(&prompt) && files.is_empty() {
            if let Some(owner) = self.owner_for(&target) {
                let busy = self.session_busy(&target);
                if !busy && owner.accepts_prompt() {
                    self.run_local_command(&owner, &target, &prompt);
                    return;
                }
            }
            // Offline or busy: park it like any prompt; the flush handles it.
            self.queue_prompt(prompt, files, expect);
            return;
        }
        // The reader has spoken: the advisor does not get to answer a turn they
        // have left, and its own follow-up must not run beside this message.
        self.supersede_advisor(&target);
        let Some(owner) = self.owner_for(&target) else {
            self.queue_prompt(prompt, files, expect);
            return;
        };
        if !owner.accepts_prompt() || !self.reserve_prompt(&target) {
            self.queue_prompt(prompt, files, expect);
            return;
        }
        self.spawn_prompt(owner, target, prompt, files);
    }

    /// Send a prompt with files attached.
    ///
    /// The files upload first -- chunked, through the `attachments` extension --
    /// and the prompt then carries one `resource_link` per file. It never
    /// carries the bytes: goose DROPS a `resource` block whose contents are a
    /// blob, which is why "attach a PDF" used to show a chip and deliver
    /// nothing (see `attachments.rs`).
    ///
    /// If any upload fails, NOTHING is sent and the failure is raised as an
    /// alert. A prompt that silently lost its attachments is the failure this
    /// path exists to remove. The upload runs on the owner of the prompt's
    /// display session (a roam peer for a roam chat), never hardwired to the
    /// main wire.
    /// Fetch a file the server shared, into this client's file cache.
    ///
    /// The other half of `ItemKind::File`: the row carries a reference, this
    /// pulls the bytes. Chunked over the SAME deterministic `tools/call` channel
    /// the upload path uses (so nothing enters the conversation, the session
    /// store or the replay), `attachments::DOWNLOAD_CHUNK` bytes at a time.
    ///
    /// Idempotent by DIGEST: the local name starts with the sha256, so tapping a
    /// file twice — or reopening a chat and tapping again — finds the finished
    /// copy and reports `Saved` without a round trip. Progress and the outcome
    /// arrive on `CoreListener::on_file`, keyed by the server-side `path`.
    pub fn fetch_file(
        &self,
        session_id: String,
        path: String,
        name: String,
        mime: String,
        sha256: String,
    ) {
        if !self.grouse_tools_wanted() {
            self.inner.listener.on_file(crate::attachments::FileEvent::Failed {
                path,
                name,
                message: "grouse-tools is disabled in Grouse settings".to_string(),
                session_id,
                request_id: String::new(),
            });
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            let display = session_id.clone();
            let report = this
                .download_one(&display, &path, &name, &sha256)
                .await;
            let event = match report {
                // The DISPLAY id travels with every event: a roam fetch is
                // keyed by path on a different peer, and a path-only client
                // FIFO cross-wired two chats fetching the same name. The core
                // has no per-request id for a fetch yet, so `request_id` is
                // honestly empty; adding one is an API change, not a fake.
                Ok((local, bytes)) => crate::attachments::FileEvent::Saved {
                    path,
                    name,
                    mime,
                    bytes,
                    local_path: local.to_string_lossy().to_string(),
                    session_id: display.clone(),
                    request_id: String::new(),
                },
                Err(message) => crate::attachments::FileEvent::Failed {
                    path,
                    name,
                    message,
                    session_id: display,
                    request_id: String::new(),
                },
            };
            this.inner.listener.on_file(event);
        });
    }

    pub fn send_prompt_with_files(
        &self,
        prompt: Prompt,
        files: Vec<Arc<dyn FileSource>>,
        expect: Option<SendExpect>,
    ) {
        if !files.is_empty() && !self.grouse_tools_wanted() {
            self.alert("grouse-tools is disabled in Grouse settings — the message and its attachments were NOT sent");
            return;
        }
        if files.is_empty() {
            self.send_prompt(prompt, expect);
            return;
        }
        // The upload belongs to the chat the prompt targets, not necessarily
        // the main wire: a file attached in a roam chat lives on that peer.
        // `expect.session_id` is a DISPLAY id, which is what `owner_for` needs.
        let Some(target) = upload_target(&expect, self.active_session_id().as_deref()) else {
            self.alert("no chat is open for those files — the message was NOT sent");
            return;
        };
        let Some(owner) = self.owner_for(&target) else {
            self.alert("no connection owns that chat — the message was NOT sent");
            return;
        };
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            let mut uploaded = Vec::with_capacity(files.len());
            for file in files {
                let name = file.name();
                match this.upload_one(&owner, &target, file).await {
                    Ok(done) => uploaded.push(done),
                    Err(message) => {
                        this.alert(format!(
                            "could not attach {name}: {message} — the message was NOT sent"
                        ));
                        return;
                    }
                }
            }
            this.send_prompt_inner(with_links(prompt, uploaded.clone()), uploaded, expect);
        });
    }

    /// Send a prompt with files attached, named by LOCAL PATH.
    ///
    /// For clients that share the core's filesystem (the desktop). Android's
    /// files are `content://` URIs and go through
    /// [`Core::send_prompt_with_files`] with its own `FileSource`. The protocol
    /// is identical -- only where the bytes come from differs.
    ///
    /// A path that cannot be opened aborts the whole send with an alert, for
    /// the same reason a failed upload does: a message that silently lost an
    /// attachment is worse than one that refused.
    pub fn send_prompt_with_paths(
        &self,
        prompt: Prompt,
        paths: Vec<String>,
        expect: Option<SendExpect>,
    ) {
        let mut sources: Vec<Arc<dyn FileSource>> = Vec::with_capacity(paths.len());
        for path in &paths {
            match crate::attachments::PathFileSource::open(path) {
                Ok(source) => sources.push(Arc::new(source)),
                Err(error) => {
                    self.alert(format!(
                        "could not attach {path}: {error} — the message was NOT sent"
                    ));
                    return;
                }
            }
        }
        self.send_prompt_with_files(prompt, sources, expect);
    }

    /// `session/cancel` (a notification; never waits for a reply).
    pub fn cancel(&self) {
        let Some(display) = self.active_session_id() else {
            return;
        };
        let Some(owner) = self.owner_for(&display) else {
            return;
        };
        // A permission request is a server->client request, not part of the
        // turn stream.  Answer it before leaving it parked forever; the
        // registry match is scoped to this Core and the exact display session.
        crate::spine::cancel_permissions_for_session(
            &display,
            self as *const Core as usize,
        );
        let params = json!({ "sessionId": owner.wire_id(&display) });
        crate::roam::runtime().spawn(async move {
            let _ = owner.notify("session/cancel", params);
        });
    }

    /// `session/set_config_option`; queues for that chat until its owner can
    /// take it (CONTRACT §4) — the same rule prompts already follow.
    pub fn set_config_option(&self, config_id: String, value: String) {
        match self.try_set_config(config_id, value) {
            Ok(()) => {}
            Err((config_id, value)) => {
                // Park it against the chat it was chosen IN, not the empty key.
                // A config pick belongs to one conversation: on a roam blip the
                // old global queue re-sent it whenever a connection came back —
                // applying the pick to whichever chat happened to be displayed
                // by then. With no chat open at all, the empty key is still right
                // (the pick was made from outside a chat).
                let key = self.active_session_id().unwrap_or_default();
                self.requeue(&key, PendingIntent::SetConfig(config_id, value));
            }
        }
    }

    /// Rename a session; the reply re-lists sessions (desktop response table).
    pub fn rename_session(&self, session_id: String, title: String) {
        self.mutate_session(
            "_goose/unstable/session/rename",
            json!({ "sessionId": session_id, "title": title }),
        );
    }

    /// Archive a session (out of `session/list`, history stays on disk); re-lists.
    pub fn archive_session(&self, session_id: String) {
        self.mutate_session(
            "_goose/unstable/session/archive",
            json!({ "sessionId": session_id }),
        );
    }

    /// Restore an archived session; re-lists.
    pub fn unarchive_session(&self, session_id: String) {
        self.mutate_session(
            "_goose/unstable/session/unarchive",
            json!({ "sessionId": session_id }),
        );
    }

    /// Delete a session outright (irreversible). Local transcript, cache and
    /// display state are cleared ONLY after the server accepts the delete; a
    /// rejection or missing capability leaves the visible chat intact.
    pub fn delete_session(&self, session_id: String) {
        let Some(owner) = self.owner_for(&session_id) else {
            return;
        };
        if !owner.supports_session_delete() {
            self.alert("session deletion is not supported by this ACP endpoint");
            return;
        }
        let core = self.clone();
        let key = session_id.clone();
        crate::roam::runtime().spawn(async move {
            let params = json!({ "sessionId": owner.wire_id(&key) });
            match crate::session::request(owner.as_ref(), "session/delete", params).await {
                Ok(_) => core.finish_session_delete(&key),
                Err(error) => core.alert(format!(
                    "session deletion failed for {key}: {error}; the chat was kept"
                )),
            }
        });
    }

    fn finish_session_delete(&self, session_id: &str) {
        self.inner.hub.store(session_id).clear();
        self.inner.hub.forget(session_id);
        self.inner.cache.forget(session_id);
        let mut state = self.inner.state.lock();
        state.incomplete.remove(session_id);
        state.sessions.retain(|session| session.id != session_id);
        state.session_freshness.remove(session_id);
        state.session_cwds.remove(session_id);
        state.session_configs.remove(session_id);
        state.session_config_known.remove(session_id);
        state.session_models.remove(session_id);
        drop(state);
        self.inner.listener.on_session_deleted(session_id.to_string());
        if let Some(peer) = self.peer_for_session(session_id) {
            peer.relist();
        } else {
            self.list_sessions();
        }
    }

    /// Connect a roam peer in browse mode (CONTRACT §6). The peer's identity
    /// is generated + persisted on first use. The label must be non-blank and
    /// contain no ':'; an invalid one is rejected with an Alert before dialing.
    pub fn roam_connect(&self, card: String, label: String) {
        // Before the registry, the identity write or any dial: an ambiguous
        // label would give two peers the same display-id namespace. The alert
        // is the only channel a void intent has to tell the client why nothing
        // happened.
        if let Err(reason) = check_roam_label(&label) {
            self.alert(format!("roam connect rejected: {reason}"));
            return;
        }
        // `close()` synchronously invokes listener callbacks and `connect`
        // dials for seconds; neither may run under the registry lock (a
        // re-entrant listener would deadlock, and every other chat's routing
        // would block for the whole dial).
        let old: Vec<Arc<RoamPeer>> = {
            let mut peers = self.inner.peers.lock();
            let mut old = Vec::new();
            peers.retain(|peer| {
                if peer.label() == label {
                    old.push(peer.clone());
                    false
                } else {
                    true
                }
            });
            old
        };
        for peer in old {
            peer.close();
        }
        let secret = self.roam_identity();
        let host: Arc<dyn crate::session::DispatchHost> = Arc::new(
            crate::session::PrefixHost::new(label.clone(), self.host(), self.inner.hub.clone()),
        );
        let peer = RoamPeer::connect(
            secret,
            card,
            label,
            self.inner.listener.clone(),
            host,
            self.inner.hub.clone(),
            self.inner.cache.clone(),
        );
        peer.set_features(self.features());
        peer.set_project_tags(
            self.inner
                .project_tags
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        self.inner.peers.lock().push(peer);
    }

    /// The device's network changed, or the app came back from the background
    /// (CONTRACT §6). Tells the shared roam endpoint to re-check its network —
    /// Android cannot tell iroh itself, so without this a dial after a Wi-Fi /
    /// cellular switch or a freeze runs over dead paths until it times out — and
    /// ends every peer's re-dial backoff, so a dropped link dials again now. A dial
    /// already in flight is abandoned and restarted once it is
    /// `RoamPeer::DIAL_GRACE` old, because it started on the network as it was.
    /// Never dials a peer that is connected or closed. Cheap and idempotent: call
    /// it on every network callback and every foreground return.
    pub fn roam_network_changed(&self) {
        let told = grouse_roam_core::roam_network_changed();
        let peers: Vec<Arc<RoamPeer>> = self.inner.peers.lock().clone();
        for peer in &peers {
            peer.wake_redial();
        }
        eprintln!(
            "grouse-core: roam network change: endpoint {}, {} peer(s) woken",
            if told { "told" } else { "not bound yet" },
            peers.len()
        );
    }

    /// Disconnect a roam peer (parallel peers stay live; only the named one
    /// is closed). Turns owned by that peer are lost with its link: without
    /// this they kept `in_flight`/`active_runs`/`incomplete` keys alive, so
    /// paging stayed blocked, prompts queued forever and reopens took the
    /// bind-only path for a chat that no longer existed on any wire.
    pub fn roam_disconnect(&self, label: String) {
        let old: Vec<Arc<RoamPeer>> = {
            let mut peers = self.inner.peers.lock();
            let mut old = Vec::new();
            peers.retain(|peer| {
                if peer.label() == label {
                    old.push(peer.clone());
                    false
                } else {
                    true
                }
            });
            old
        };
        for peer in old {
            peer.close();
        }
        let was_active = {
            let mut active = self.inner.active_peer_label.write();
            if *active == Some(label.clone()) {
                *active = None;
                true
            } else {
                false
            }
        };
        if was_active {
            self.inner.hub.clear_display();
        }
        let prefix = format!("roam:{label}:");
        let keys = {
            let state = self.inner.state.lock();
            let mut keys: Vec<String> = state
                .in_flight
                .iter()
                .chain(state.active_runs.keys())
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect();
            keys.sort();
            keys.dedup();
            keys
        };
        self.turns_lost(keys);
    }

    /// Open a session on a roam peer; the peer becomes the chat owner until a
    /// Main session is opened. Its transcript is peer-owned (never cached).
    pub fn roam_open_session(&self, label: String, session_id: String) {
        // A prefixed id already names its peer, so it goes through the same door as
        // every other open. The label lookup below is for a caller that passes a RAW
        // peer session id (no prefix) — the shape this intent was written for.
        if self.peer_for_session(&session_id).is_some() {
            self.open_session(session_id);
            return;
        }
        self.open_on_peer(&label, session_id);
    }

    /// The one peer-open body, shared by [`Self::open_session`] and
    /// [`Self::roam_open_session`].
    ///
    /// Takes the LABEL, not the peer: this impl block is `#[uniffi::export]`, and the
    /// macro rejects a signature carrying `Arc<RoamPeer>`.
    fn open_on_peer(&self, label: &str, session_id: String) {
        let peer = self
            .inner
            .peers
            .lock()
            .iter()
            .find(|peer| peer.label() == label)
            .cloned();
        let Some(peer) = peer else { return };
        // A raw peer session id (no `roam:<label>:` prefix) reaches here from
        // the legacy `roam_open_session` shape; normalize it to the display id
        // the hub, the gate and the peer's load all key on. A raw key displayed
        // here would never match the store that load paints into.
        let session_id = if session_id.starts_with(crate::session::ROAM_PREFIX) {
            session_id
        } else {
            format!("roam:{label}:{session_id}")
        };
        // Never substitute the main machine's cwd for a Roam session. Resolve
        // it before claiming/painting so a missing cwd cannot strand an open
        // admission token.
        let cwd = crate::session::ChatEndpoint::session_cwd(peer.as_ref(), &session_id)
            .unwrap_or_default();
        if cwd.is_empty() {
            self.on_session_open_failed(
                session_id,
                "no known working directory for this Roam session".to_string(),
            );
            return;
        }
        if !peer.claim_open(&session_id) {
            self.queue_open(session_id.clone(), false);
            return;
        }
        *self.inner.active_peer_label.write() = Some(label.to_string());
        // The store is the single display source; the peer paints into it.
        let store = self.inner.hub.display(&session_id);
        // Paint the saved chat NOW. The peer's own open (paint, then load) is a
        // command on its loop, and that loop only runs once the dial is up — so
        // a chat opened while its peer was still dialing (a notification tapped
        // from a cold start) sat blank for the whole dial, with its transcript
        // on disk. The peer's paint that follows is the same rows: a no-op.
        if session_id.starts_with(crate::session::ROAM_PREFIX) {
            self.paint_saved(&store, &session_id);
        }
        peer.open_session(session_id, cwd);
    }

    /// Create a fresh session on a roam peer; the peer becomes the chat owner
    /// until a Main session is opened. With no explicit cwd, the peer uses a
    /// cwd already known from its own sessions; if none exists, creation is
    /// refused rather than borrowing Main's cwd.
    pub fn roam_new_session(&self, label: String) {
        if let Err(reason) = check_roam_label(&label) {
            self.alert(format!("roam new session rejected: {reason}"));
            return;
        }
        let peer = self
            .inner
            .peers
            .lock()
            .iter()
            .find(|peer| peer.label() == label)
            .cloned();
        let Some(peer) = peer else { return };
        *self.inner.active_peer_label.write() = Some(label);
        // Do not borrow the main server's cwd for a remote session/new. The
        // peer rejects an empty cwd before queuing the request.
        peer.new_session(String::new());
    }

    /// Create a fresh session on a roam peer in a caller-chosen working dir.
    /// goose natively honors the cwd on `session/new` (a `serve --roam` host
    /// otherwise defaults to $HOME); the UI long-presses the new-chat button
    /// on a roam endpoint to supply it. Blank/whitespace uses a cwd already
    /// known on the peer; the main connection's cwd is never a fallback.
    pub fn roam_new_session_in(&self, label: String, cwd: String) {
        if let Err(reason) = check_roam_label(&label) {
            self.alert(format!("roam new session rejected: {reason}"));
            return;
        }
        let peer = self
            .inner
            .peers
            .lock()
            .iter()
            .find(|peer| peer.label() == label)
            .cloned();
        let Some(peer) = peer else { return };
        *self.inner.active_peer_label.write() = Some(label);
        // An explicitly supplied cwd is allowed for session/new; a blank one
        // resolves only from the peer's own metadata, never Main's cwd.
        peer.new_session(cwd.trim().to_string());
    }

    /// A fresh session on a roam peer, in a mode (`grouse.mode`: dev). The tag rides
    /// `session/new` on THAT peer, so a roam chat is a dev chat exactly like a local
    /// one — the mode is stored by the peer's own goose.
    pub fn roam_new_session_with_mode(
        &self,
        label: String,
        cwd: String,
        mode: Option<String>,
    ) {
        if let Err(reason) = check_roam_label(&label) {
            self.alert(format!("roam new session rejected: {reason}"));
            return;
        }
        let peer = self
            .inner
            .peers
            .lock()
            .iter()
            .find(|peer| peer.label() == label)
            .cloned();
        let Some(peer) = peer else { return };
        *self.inner.active_peer_label.write() = Some(label);
        // As with the other peer creation APIs, only an explicit cwd is sent;
        // blank input is rejected locally instead of borrowing Main's path.
        peer.new_session_in_mode(cwd.trim().to_string(), mode);
    }

    /// Answer one standard ACP `elicitation/create` request. `action` is
    /// `accept`, `decline`, or `cancel`; `content` is a JSON object for an
    /// accepted form and may be empty for the other actions. The request id is
    /// scoped to this Core, so a stale id cannot answer another client's form.
    pub fn respond_elicitation(&self, request_id: String, action: String, content: String) {
        if !crate::spine::answer_request(
            crate::spine::PendingRequest::Elicitation,
            &request_id,
            crate::spine::elicitation_answer(&action, &content),
            Some(self as *const Core as usize),
        ) {
            self.alert(format!("no pending elicitation for request {request_id}"));
        }
    }

    /// Answer a permission request (CONTRACT §5); routes to the active peer
    /// when one owns the chat.
    pub fn respond_permission(&self, tool_call_id: String, outcome: PermissionOutcome) {
        // The prompt's OWNING connection is registered by tool_call_id: a
        // prompt raised on the main wire must stay answerable while a roam chat
        // is on screen (and vice versa). Only fall back to ownership-by-screen
        // for responders that predate that registry.
        if crate::spine::respond_permission(
            &tool_call_id,
            outcome.clone(),
            Some(self as *const Core as usize),
        )
        .is_ok()
        {
            return;
        }
        if let Some(peer) = self.active_peer() {
            let _ = peer.respond_permission(&tool_call_id, outcome);
            return;
        }
        if let Some(conn) = self.inner.conn.lock().clone() {
            let _ = conn.respond_permission(&tool_call_id, outcome);
        }
    }

    // -- getters (CONTRACT §3.3): immutable snapshots owned by the core. --

    pub fn status(&self) -> ConnectionStatus {
        self.inner.state.lock().status.clone()
    }

    /// `ready` ⇔ an open session id exists (CONTRACT §4).
    pub fn ready(&self) -> bool {
        self.active_session_id().is_some()
    }

    /// The MAIN wire is up — its handshake completed — whether or not a session
    /// is bound.
    ///
    /// [`Core::ready`] answers CONTRACT §4's narrower question ("is there an
    /// open session id") and is therefore FALSE on a wire brought up by
    /// [`Core::connect_attach`], which deliberately binds none. A client asking
    /// "may I reuse this connection instead of dialling again?" wants this:
    /// `session/list`, projects and My Day all work on an attached wire.
    pub fn connected(&self) -> bool {
        self.inner
            .conn
            .lock()
            .as_ref()
            .is_some_and(|conn| conn.is_ready())
    }

    /// Read-only snapshot of the negotiated capabilities for `session_id`
    /// (`EndpointCapabilities`). An empty id selects the MAIN wire. Empty/
    /// default is returned before the first handshake or when disconnected.
    /// Clients use this on Ready/session open to hide or disable Goose-only
    /// controls and history/list/delete controls the endpoint does not advertise.
    pub fn capabilities(&self, session_id: String) -> EndpointCapabilities {
        let caps = if session_id.is_empty() {
            self.inner.conn.lock().clone().and_then(|conn| {
                if conn.is_ready() {
                    conn.server_capabilities()
                } else {
                    None
                }
            })
        } else {
            self.owner_for(&session_id)
                .and_then(|owner| owner.server_capabilities())
        };
        let Some(caps) = caps else {
            return EndpointCapabilities::default();
        };
        EndpointCapabilities {
            goose_support: caps.supports_goose(),
            session_list: caps.session_list,
            load_session: caps.load_session,
            session_delete: caps.session_delete,
            protocol_version: caps.protocol_version,
            agent_name: caps.agent_name,
            agent_version: caps.agent_version,
        }
    }

    /// Whether a turn is still outstanding for `session_id` — the core's
    /// authoritative view of the wire, as opposed to a client's own "I sent
    /// something and have not seen the end" flag.
    ///
    /// A UI uses it to reconcile a turn it believes is running but which the
    /// core has already closed (a lost `on_run_ended`): sending behind a dead
    /// turn parks the message in a queue nothing will ever drain.
    pub fn turn_in_flight(&self, session_id: String) -> bool {
        self.inner.state.lock().in_flight.contains(&session_id)
    }

    /// One line of turn state, for a chat that is (or looks) stuck.
    ///
    /// The core owns this answer — it holds the turn, the run id goose announced,
    /// and the idle clock — so a client never has to infer it
    /// from the rows it happens to have received. Empty when no turn is in flight.
    ///
    /// `run none` with a growing idle time is the signature to look for: goose owns
    /// no run, so nothing on the server is going to speak about this turn again.
    /// The turn lifecycle log, oldest first (see [`CoreState::turn_log`]).
    /// Rendered by the client when a chat will not stop saying "working".
    pub fn turn_log(&self) -> String {
        let mut out: Vec<String> = {
            let state = self.inner.state.lock();
            state.turn_log.iter().cloned().collect()
        };
        // Paint-path evidence: the last display transitions and the gate drops
        // that kept an op off the wire (e.g. an echo or a turn lost while a
        // fresh open was replaying). Shared by both clients because it is core state.
        for line in self.inner.hub.trace_lines() {
            out.push(format!("  TRACE  {line}"));
        }
        if let Some(key) = self.inner.hub.displayed_key() {
            let store = self.store_for(&key);
            let (replaying, suppressing) = {
                let state = self.inner.state.lock();
                (
                    state.replaying.contains(&key),
                    state.suppressing.contains(&key),
                )
            };
            out.push(format!(
                "  STATE  displayed={} held={} held_ops={} items={} replaying={} suppressing={}",
                key,
                store.emissions_held(),
                store.held_drops(),
                store.len(),
                replaying,
                suppressing
            ));
        }
        // Panics last, so they read as the consequence of the lines above them.
        if let Ok(log) = panics().lock() {
            for line in log.iter() {
                out.push(format!("  PANIC  {line}"));
            }
        }
        out.join("\n")
    }

    pub fn turn_diag(&self, session_id: String) -> String {
        let (in_flight, run, replaying, suppressing) = {
            let state = self.inner.state.lock();
            (
                state.in_flight.contains(&session_id),
                state.active_runs.get(&session_id).cloned(),
                state.replaying.contains(&session_id),
                state.suppressing.contains(&session_id),
            )
        };
        if !in_flight {
            return String::new();
        }
        let store = self.store_for(&session_id);
        let idle = store.idle_for().as_secs();
        let run = match run {
            Some(id) if !id.is_empty() => id.chars().take(8).collect::<String>(),
            _ => "none".to_string(),
        };
        let server = if run == "none" {
            " · no server run"
        } else if self.follows_a_run(&session_id) {
            " · running on another connection"
        } else {
            " · server run live"
        };
        format!(
            "run {run} · idle {idle}s · {} items · {}{server} · displayed={} · held={} · held_ops={} · suppressing={}",
            store.len(),
            if replaying { "replaying" } else { "live" },
            if self.inner.hub.is_displayed(&session_id) { "yes" } else { "no" },
            if store.emissions_held() { "yes" } else { "no" },
            store.held_drops(),
            if suppressing { "yes" } else { "no" },
        )
    }

    /// Outbound image rescale (CONTRACT §8.1). UI setting, core policy: the
    /// default is ON, and the UI persists its own toggle so the core need not
    /// store anything.
    pub fn set_image_rescale(&self, enabled: bool) {
        self.inner
            .image_rescale
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn image_rescale(&self) -> bool {
        self.inner.image_rescale.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The master switch: everything grouse adds that stock goose does not have
    /// (docs/NON_STANDARD.md). ON is the whole product; OFF is a plain goose client.
    ///
    /// Gated when OFF, in the core: My Day's `grouse-tools__*` calls, the thread map and
    /// its notes, the area timeline, the sensitivity readout, the Assistant chat's entry
    /// points (`open_thread`), the dev advisor and the tool-run labels, plus the
    /// `grouse.mode` / `grouse.project` tags written at `session/new`. The CLIENTS gate their
    /// own halves off the same flag: push registration and handling, the My Day and Assistant
    /// entry points, the thread panel and the advisor setting.
    ///
    /// Nothing a stock goose server provides is gated: ACP, the `_goose/unstable/…` methods
    /// (present in stock 1.59), recipes, schedules, sources, projects, provider config, MCP
    /// Apps, roam, and dictation all keep working with the switch off.
    ///
    /// (No `star` after a slash in these docs: uniffi copies them verbatim into Kotlin, where
    /// a slash-star closes the block comment and breaks every binding after it.)
    ///
    /// Turning it off forgets what the extra stack had cached in memory: the thread map and
    /// the last board notes. The on-disk My Day paint is left alone (it is what a re-enable
    /// wants) and `tasks_paint` refuses to serve it while off.
    pub fn set_features(&self, enabled: bool) {
        let was = self.features();
        self.inner
            .features
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        if was && !enabled {
            self.clear_grouse_tool_state();
            self.note("features: OFF — no My Day, threads, Assistant, advisor, run labels or push");
        } else if !was && enabled {
            self.note("features: ON");
        }
        // The live wire writes the tags on `session/new`, so it has to know too.
        if let Some(conn) = self.inner.conn.lock().clone() {
            conn.set_features(enabled);
            conn.set_projects(self.projects_enabled() && enabled && self.grouse_tools_enabled());
        }
        for peer in self.inner.peers.lock().iter() {
            peer.set_features(enabled);
        }
    }

    /// Sub-switch under the master: the versioned grouse-tools MCP contract. OFF refuses
    /// file transfer and every client-initiated grouse tool call; the UI also hides the
    /// attachment, push and My Day entry points. Default ON for upgrade compatibility.
    pub fn set_grouse_tools(&self, enabled: bool) {
        let was = self.grouse_tools_enabled();
        self.inner
            .grouse_tools
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        if was && !enabled {
            self.clear_grouse_tool_state();
        }
        self.note(format!("features: grouse-tools {}", if enabled { "ON" } else { "OFF" }));
        if let Some(conn) = self.inner.conn.lock().clone() {
            conn.set_projects(self.projects_enabled() && self.features() && enabled);
        }
    }

    pub fn grouse_tools_enabled(&self) -> bool {
        self.inner
            .grouse_tools
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Enable the project memory/instructions path. Default OFF preserves legacy projects.
    pub fn set_projects_enabled(&self, enabled: bool) {
        self.inner
            .projects
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        if let Some(conn) = self.inner.conn.lock().clone() {
            conn.set_projects(enabled && self.features() && self.grouse_tools_enabled());
        }
        self.note(format!("features: projects {}", if enabled { "ON" } else { "OFF" }));
    }

    pub fn projects_enabled(&self) -> bool {
        self.inner
            .projects
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn note_project_catalog(&self) {
        self.inner
            .project_tags
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(conn) = self.inner.conn.lock().clone() {
            conn.set_project_tags(true);
        }
        for peer in self.inner.peers.lock().iter() {
            peer.set_project_tags(true);
        }
    }

    /// Sub-switch under the master: the assistant stack only (My Day, threads, the Assistant
    /// chat). Its own gate so the boundary can be "goose + my assistant" as well as either
    /// extreme.
    pub fn set_assistant_stack(&self, enabled: bool) {
        self.inner
            .assistant
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        if !enabled {
            self.inner.thread_map.lock().clear();
            self.inner.last_notes.lock().clear();
        }
        self.note(format!("features: assistant stack {}", if enabled { "ON" } else { "OFF" }));
    }

    pub fn assistant_stack(&self) -> bool {
        self.inner
            .assistant
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn features(&self) -> bool {
        self.inner.features.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The gate every grouse-only intent goes through. One log line per refused call, not per
    /// turn: a client that keeps asking while the switch is off is a client bug worth seeing.
    fn features_wanted(&self) -> bool {
        if !self.features() {
            self.note("features: call refused — the switch is off");
            return false;
        }
        true
    }

    /// Every caller of this one is an assistant-stack call (My Day, threads, timeline,
    /// sensitivity, the Assistant chat), so it checks both sub-switches as well as the master.
    fn assistant_wanted(&self) -> bool {
        if !self.grouse_tools_wanted() {
            return false;
        }
        if !self.assistant_stack() {
            self.note("features: assistant call refused — its sub-switch is off");
            return false;
        }
        true
    }

    /// My Day and the other main-wire assistant tools have no portable ACP
    /// fallback. Check the negotiated endpoint before spawning work or minting
    /// a hidden session; the user feature switches alone do not prove that the
    /// server implements Goose's unstable methods.
    fn main_goose_supported(&self) -> bool {
        self.inner
            .conn
            .lock()
            .as_ref()
            .is_some_and(|conn| conn.is_ready() && conn.supports_goose())
    }

    // -- My Day: assistant-state items over a deterministic tools/call -------
    //
    // No model turn: the tab must open in milliseconds, and a tool call is the
    // only thing on this wire that answers without inference. See `tasks.rs` for
    // why the calls run on a hidden `auto`-mode session (goose refuses app tool
    // calls in every other mode at `crates/goose/src/acp/server/tools.rs`).

    /// Re-read the open and closed task lists; the answer arrives on `on_tasks`.
    pub fn tasks_refresh(&self) {
        if !self.assistant_wanted() || !self.main_goose_supported() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move { this.tasks_refresh_now().await });
    }

    /// An area's whole history as ONE ordered list (CONTRACT §3.8): the thread chat's
    /// conversation, the My Day cards for that area, and every action taken on them.
    ///
    /// Two sources, one clock. The chat rows carry `Item::created` — the server's
    /// `_meta.goose.created` — and assistant-state answers its cards and actions with its
    /// own timestamps; both are epoch seconds by the time `tasks::merge_timeline` sorts
    /// them. That merge lives in the core so the two renderers cannot disagree about ties
    /// or about unstamped rows.
    ///
    /// Async because the cards come from `thread_timeline` over the hidden `auto`-mode
    /// session My Day already uses; the conversation half is local. The answer arrives on
    /// `on_thread_timeline`, and a failure is silent on purpose: an unreadable board must
    /// not take the conversation down with it.
    pub fn thread_timeline(&self, label: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move { load_thread_timeline(&this, label).await });
    }


    /// Read — or set, when `level` is not empty — how eagerly the assistant surfaces
    /// things, and report what each level would do (CONTRACT §3.9).
    ///
    /// The set lands FIRST: asking for the preview before the write settles would show the
    /// old level's numbers under the new level's name, which is the one failure a
    /// calibration readout cannot afford.
    pub fn sensitivity(&self, level: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            if !level.is_empty() {
                let _ = this
                    .tasks_call(|wire| crate::tasks::sensitivity_params(wire, &level))
                    .await;
            }
            let raw = this
                .tasks_call(crate::tasks::sensitivity_preview_params)
                .await;
            if let Ok(data) = raw {
                this.inner.listener.on_sensitivity(data);
            }
        });
    }

    /// The conversation half of a timeline, from the store the core already holds.
    ///
    /// Text rows only: a tool chip is the chat's own business, not something that
    /// happened to the area, and a thought is scaffolding. `created` is 0 for a row the
    /// server never stamped, which the merge sorts last rather than dating to 1970.
    fn timeline_chat(&self) -> Vec<TimelineRow> {
        let Some(store) = self.inner.hub.displayed_store() else {
            return Vec::new();
        };
        store
            .rich_transcript()
            .into_iter()
            .filter(|item| matches!(item.kind, ItemKind::User | ItemKind::Agent))
            .filter(|item| !item.text.trim().is_empty())
            .map(|item| TimelineRow {
                at: item.created,
                kind: "chat".to_string(),
                id: item.id,
                role: if item.kind == ItemKind::User {
                    "user".to_string()
                } else {
                    "agent".to_string()
                },
                text: item.text,
                ..Default::default()
            })
            .collect()
    }

    /// The active chat's WORK LANES: its delegate/sub-agent runs, oldest first — work it
    /// handed OFF, not the steps it is taking itself (CONTRACT §3.7). An ordinary call,
    /// even one still in flight, is the transcript's business: its chip is already
    /// pulsing there, and calling a running `shell` command "background work" was wrong
    /// enough to generate a bug report (2026-11-12).
    ///
    /// A getter, not an event stream: it is derived from the transcript the core already
    /// holds, so a client asks when its panel is visible and after an item arrives. It
    /// covers the whole store rather than the painted window, so a delegate that started
    /// forty rows ago is still in the list.
    pub fn activity(&self) -> Vec<ActiveWork> {
        // The DISPLAYED chat, not the wire's active id: they are the same thing while a
        // chat is open, and this is the one that survives a peer chat, a cached paint and
        // a test with no wire at all.
        let Some(store) = self.inner.hub.displayed_store() else {
            return Vec::new();
        };
        // "Running" needs THREE things, and the first version of this got that wrong in a
        // way the user caught: `in_progress` plus a live turn counted every call whose
        // response never came, so this chat reported "26 running" whenever a turn began.
        //
        //   1. the chat actually holds a turn (`in_flight`), and
        //   2. the call is `in_progress`, and
        //   3. the call belongs to THIS turn — its position is after the newest prompt.
        //
        // A tool call whose response never arrives (a stopped turn, a dropped wire) keeps
        // `in_progress` in the stored history forever; 26 such rows sat before this chat's
        // latest prompt (measured 2026-11-08), and only the position check excludes them.
        let live = self
            .inner
            .hub
            .displayed_key()
            .map(|key| self.inner.state.lock().in_flight.contains(&key))
            .unwrap_or(false);
        let items = store.rich_transcript();
        // Where this turn starts: the newest prompt's position. Nothing before it can be
        // running, whatever its stored status says.
        let turn_floor = items
            .iter()
            .filter(|item| item.kind == ItemKind::User)
            .map(|item| item.seq)
            .max()
            .unwrap_or(0);
        // An ordinary call is live only while its response is outstanding. BACKGROUND work
        // is not: a delegate's call returns an ack the second it is issued, so `in_progress`
        // is never true for it — and the panel therefore said "done" the moment three
        // subagents were fired while they were still working (reported 2026-11-13). goose
        // runs the child INSIDE the delegating turn, so for background work the turn is the
        // clock: live turn + fired in this turn = still working.
        let running_now =
            |status: &str, seq: u32, background: bool| live && seq > turn_floor && (background || status == "in_progress");
        let mut lanes = Vec::new();
        for item in &items {
            match item.kind {
                ItemKind::Tool => {
                    // A child step is proof of a subagent even when the call's NAME is
                    // unknown — a cache paint drops `tool_names`, a replay restores it.
                    let background = is_background_work(store.tool_name_of(&item.id).as_deref())
                        || !item.steps.is_empty();
                    let running = running_now(&item.status, item.seq, background);
                    // Named for the WORK, not the tool that does it (gh #46).
                    let title = lane_title(&item.summary, &item.text, &item.detail);
                    if let Some(lane) = work_lane(&item.id, &title, &item.detail,
                                                  &item.status, &item.steps, running,
                                                  background) {
                        lanes.push(lane);
                    }
                }
                ItemKind::ToolGroup => {
                    for call in &item.calls {
                        let background = is_background_work(store.tool_name_of(&call.id).as_deref())
                            || !call.steps.is_empty();
                        let running = running_now(&call.status, call.seq, background);
                        // A group child has no summary of its own — the group's
                        // describes the whole run — so its call names it.
                        let title = lane_title("", &call.title, &call.detail);
                        if let Some(lane) = work_lane(&call.id, &title, &call.detail,
                                                      &call.status, &call.steps, running,
                                                      background) {
                            lanes.push(lane);
                        }
                    }
                }
                _ => {}
            }
        }
        lanes
    }

    /// Paint the LAST COMPLETE board from disk, marked `cached: true`, so opening
    /// the tab shows what it last showed instead of a spinner while the refresh
    /// runs. Returns whether anything was painted.
    ///
    /// Separate from `tasks_refresh` on purpose: a refresh needs the wire, and the
    /// moment the cache matters most is the one where the wire is not there yet
    /// (cold start, offline, roaming). It is a disk read and one callback, so a
    /// client calls it on every open and then refreshes if it is online.
    ///
    /// Only a COMPLETE board is ever written (see `save_my_day`), so what this
    /// paints is a real answer — never a half-refreshed one whose failed section
    /// would read as "nothing is open".
    pub fn tasks_paint(&self) -> bool {
        if !self.assistant_stack() || !self.features() || !self.grouse_tools_enabled() {
            return false;
        }
        let Some(json) = self.inner.cache.load_tasks() else {
            return false;
        };
        self.inner
            .listener
            .on_tasks(crate::tasks::cached_envelope(&json));
        true
    }

    /// Close an item: `done` (it happened), `dropped` (it no longer matters) or
    /// `expired`. `resolution` is the one line that makes the history explain
    /// itself — without it the next briefing re-raises what the user just closed.
    pub fn task_close(&self, id: String, state: String, resolution: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.task_action(|wire| crate::tasks::close_params(wire, &id, &state, &resolution))
                .await;
        });
    }

    pub fn task_snooze(&self, id: String, until: String, reason: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.task_action(|wire| crate::tasks::snooze_params(wire, &id, &until, &reason))
                .await;
        });
    }

    /// Record what the user did about an item: `acted` closes it, `dismissed`
    /// snoozes a week, `wrong` halves its confidence, `muted` silences a month.
    /// The only learning signal assistant-state has.
    pub fn task_react(&self, id: String, reaction: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.task_action(|wire| crate::tasks::react_params(wire, &id, &reaction))
                .await;
        });
    }

    /// What Colin did with a row's prepared work (a drafted reply, the steps, the
    /// options): `used` or `dismissed`.
    ///
    /// `content` is the `hash` the card was drawn with. assistant-state refuses a
    /// verdict on any other version of the text, and the row itself stays open:
    /// using a draft is not the same as the thing being done.
    pub fn prepared_decide(&self, id: String, content: String, verdict: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.task_action(|wire| crate::tasks::prepared_params(wire, &id, &content, &verdict))
                .await;
        });
    }

    /// The Send tap on a drafted reply: the core first verifies the grouse-tools
    /// contract/capability handshake, then sends only the exact hash and confirmed To/Cc
    /// to `grouse-tools__state_prepared_send`. The server revalidates and executes the
    /// allowlisted action and records the outcome. A lost response means CHECK SENT,
    /// never an automatic retry or a fallback to a direct Nextcloud call.
    pub fn prepared_send(&self, id: String, content: String, to: String, cc: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.run_prepared_send(&id, &content, &to, &cc).await;
            this.tasks_refresh_now().await;
        });
    }

    /// One tap on a decision card: which option Colin chose.
    ///
    /// The answer is recorded in assistant-state (the question is an item, and it
    /// closes with the choice), so the card disappears from My Day and the next
    /// run sees what was decided. The chosen option's `effect` is the instruction
    /// the assistant carries out.
    pub fn decision_answer(&self, id: String, option: String) {
        if !self.assistant_wanted() {
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            this.task_action(|wire| crate::tasks::answer_params(wire, &id, &option))
                .await;
        });
    }

    /// The bound session of the active chat (the roam peer's, when one owns
    /// the chat).
    pub fn active_session_id(&self) -> Option<String> {
        if let Some(peer) = self.active_peer() {
            return peer.active_session_id();
        }
        self.inner
            .conn
            .lock()
            .as_ref()
            .and_then(|conn| conn.active_session_id())
    }

    pub fn sessions(&self) -> Vec<SessionSummary> {
        self.inner.state.lock().sessions.clone()
    }

    /// The connection that owns a DISPLAY session id, as data (audit §3).
    ///
    /// A known roam peer is resolved by the same longest-prefix match routing
    /// uses. For a `roam:` id whose peer is gone (or whose label was nested by
    /// an older client), the longest KNOWN label still wins; failing that, the
    /// first component is the namespace and the rest is the wire id. Either
    /// way a `roam:` id reports `"roam"`, never a false `"main"`.
    pub fn session_owner(&self, session_id: String) -> SessionOwner {
        let labels: Vec<String> = self
            .inner
            .peers
            .lock()
            .iter()
            .map(|peer| peer.label().to_string())
            .collect();
        classify_session_owner(&session_id, &labels)
    }

    /// Main session list plus every connected peer's list, in one snapshot.
    ///
    /// Peer ids already carry the `roam:<peer>:` prefix (see
    /// [`crate::roam::RoamPeer::sessions`]), so no client has to keep a separate
    /// roam model or re-add the namespace. The main list wins on id collision.
    pub fn all_sessions(&self) -> Vec<SessionSummary> {
        let mut all = self.inner.state.lock().sessions.clone();
        let peers = self.inner.peers.lock().clone();
        for session in crate::roam::all_peer_sessions(&peers) {
            if !all.iter().any(|existing| existing.id == session.id) {
                all.push(session);
            }
        }
        all
    }

    /// The accumulated active-session transcript.
    pub fn transcript(&self) -> Vec<Message> {
        self.store()
            .map(|store| store.transcript())
            .unwrap_or_default()
    }

    /// The rich item snapshot of the active session (docs/TRANSCRIPT_MODEL.md).
    pub fn rich_transcript(&self) -> Vec<Item> {
        self.store()
            .map(|store| store.rich_transcript())
            .unwrap_or_default()
    }

    /// The artifacts shelf for a session: files and images in its transcript,
    /// in transcript order (gh#123). Pure view over the store — no extra state.
    /// Ask whether any of `session_ids` has a run in flight right now (grouse#62,
    /// tier 2): the client's drawer/sidebar sends what it is showing and the core
    /// caps, throttles and routes the probes. A run found is adopted through the
    /// same `session/info` path an open uses and announced on `on_active_run`; a
    /// probe never ends a run, and an unprobed chat is never shown as idle.
    pub fn probe_active_runs(&self, session_ids: Vec<String>) {
        self.probe_active_runs_impl(session_ids);
    }

    pub fn artifacts(&self, session_id: String) -> Vec<Artifact> {
        artifacts_from_items(&self.store_for(&session_id).rich_transcript())
    }

    /// One rich item by id from the displayed session.
    pub fn item(&self, id: String) -> Option<Item> {
        self.store().and_then(|store| store.item(&id))
    }

    /// The pagination cursor for the displayed session.
    pub fn window(&self) -> TranscriptWindow {
        self.store()
            .map(|store| store.window())
            .unwrap_or(TranscriptWindow {
                oldest_id: String::new(),
                newest_id: String::new(),
                has_older: false,
                cached: false,
            })
    }

    /// Extend the client's window backward by `count` items
    /// (docs/TRANSCRIPT_MODEL.md, "Windows").
    ///
    /// Two sources, in this order:
    ///
    /// 1. the STORE, which holds everything this client has already fetched —
    ///    no cache read, no wire call;
    /// 2. the WIRE, when the store is at its own origin and the server reported
    ///    history behind it (`_meta.replaySkipped`). One page is fetched, spliced
    ///    in front of the store, and then served like any other older batch.
    ///
    /// Either way the client sees `Upsert` per older item (oldest-first) + a
    /// refreshed `Window`; `has_older: false` means there is nothing further
    /// back, from either source.
    pub fn load_older(&self, count: u32) {
        let Some(key) = self.inner.hub.displayed_key() else {
            return;
        };
        let store = self.store_for(&key);
        if store.can_load_older() {
            store.load_older(count as usize);
            return;
        }
        // At the store's origin. A page is owed only while the server still
        // holds history and pages are not failing; otherwise settle the client's
        // cursor with the (empty) batch it is waiting for.
        let (pageable, in_flight) = {
            let state = self.inner.state.lock();
            match state.backfill.get(&key) {
                Some(b) => (
                    b.skipped > 0 && b.failures < PAGE_FAILURES,
                    b.page.is_some(),
                ),
                None => (false, false),
            }
        };
        if in_flight {
            // The page in flight will answer this scroll when it lands (see
            // `Backfill::wait`). Emitting a cursor now would make a client that
            // is draining the history spin between two threads.
            let mut state = self.inner.state.lock();
            state
                .backfill
                .entry(key.to_string())
                .or_default()
                .wait = Some(count as usize);
            return;
        }
        if !pageable {
            store.load_older(count as usize);
            return;
        }
        if !self.can_page(&key) {
            // A turn or replay owns the notification stream. Leave the cursor
            // untouched; the reader can ask again after it settles.
            return;
        }
        let core = self.clone();
        let count = count as usize;
        crate::roam::runtime().spawn(async move {
            core.page(&key, count, PageReason::Scroll(count)).await;
        });
    }

    pub fn config(&self) -> Vec<ConfigOption> {
        self.inner.state.lock().config.clone()
    }

    /// Rewrite each tool run's label with a short model-written line at the end
    /// of a turn (issue #13). On by default; the request runs on a hidden
    /// session after the turn, so it never delays a reply or appears in a chat.
    pub fn set_run_summaries(&self, on: bool) {
        self.inner.state.lock().run_summaries = on;
    }

    /// Whether the model rewrites run labels (issue #13).
    pub fn run_summaries(&self) -> bool {
        self.inner.state.lock().run_summaries
    }

    /// Review every DEV-session turn on a hidden session, from now on. Global by
    /// design: this is "my dev chats get a second opinion", not a per-chat flag to
    /// remember. Off by default — each review is a real model call.
    pub fn set_advisor(&self, on: bool) {
        let features = self.features();
        let (changed, have_server_commands, merged) = {
            let mut state = self.inner.state.lock();
            let changed = state.advisor != on;
            state.advisor = on;
            let have = !state.server_commands.is_empty();
            (changed, have, merged_commands(&state, features))
        };
        // The offer changed: re-announce the merged list so an open composer's
        // `/advisor` autocomplete appears/disappears without a reload.
        if changed && have_server_commands {
            self.inner.listener.on_commands(merged);
        }
    }

    pub fn advisor(&self) -> bool {
        self.inner.state.lock().advisor
    }

    /// Side-channel work in flight right now, keyed by kind ("advisor", "labels")
    /// with the number of passes running — the value last announced on
    /// `on_hidden_work` (gh#121). A client that resumed after a background freeze
    /// may have missed the edge, so it asks instead of assuming idle.
    pub fn hidden_work(&self) -> HashMap<String, i32> {
        self.inner.state.lock().hidden_work.clone()
    }
}

// ---------------------------------------------------------------------------
// Core internals shared by the sibling `impl Core` modules: store access,
// turn lifecycle, caches, reply handling and remote-change resync.
// ---------------------------------------------------------------------------

/// Merge a partial or full config-option list into `existing`: an incoming
/// option that carries no `choices` (a `set_config_option` reply, or a typed
/// `config_option_update`) must not wipe the list already known for that id.
fn merge_config_options(existing: &mut Vec<ConfigOption>, options: Vec<ConfigOption>) {
    for option in options {
        match existing.iter_mut().find(|o| o.id == option.id) {
            Some(current) => {
                current.value = option.value.clone();
                if !option.name.is_empty() {
                    current.name = option.name;
                }
                if !option.choices.is_empty() {
                    current.choices = option.choices;
                }
                // Partial replies (especially typed notifications) may omit
                // the kind. Do not erase a kind already learned from a full
                // option list, but do accept a newly identified kind.
                if !option.kind.is_empty() && (current.kind.is_empty() || option.kind != "unknown")
                {
                    current.kind = option.kind.clone();
                }
            }
            None => existing.push(option),
        }
    }
}

impl Core {
    fn live_completion_current(&self, gen: u64) -> bool {
        !self
            .inner
            .endpoint_transitioning
            .load(std::sync::atomic::Ordering::SeqCst)
            && self.inner.state.lock().conn_gen == gen
    }

    fn endpoint_change_open_failed(&self, session_id: &str) {
        let message = "endpoint change in progress; retry the refresh".to_string();
        self.note(format!("open {session_id}: {message}"));
        self.inner
            .listener
            .on_session_open_failed(session_id.to_string(), message);
    }

    fn clear_grouse_tool_state(&self) {
        self.inner.tool_prefix.lock().clear();
        *self.inner.tasks_session.lock() = None;
        self.inner.file_sessions.lock().clear();
        self.inner.thread_map.lock().clear();
        self.inner.last_notes.lock().clear();
    }

    /// The grouse-tools gate every client-initiated contract call goes through.
    fn grouse_tools_wanted(&self) -> bool {
        if !self.features_wanted() {
            return false;
        }
        if !self.grouse_tools_enabled() {
            self.note("features: grouse-tools call refused — its sub-switch is off");
            return false;
        }
        true
    }

    /// The store of the chat the UI is showing, if any.
    fn store(&self) -> Option<Arc<TranscriptStore>> {
        self.inner.hub.displayed_store()
    }

    /// Seed the drawer and cwd/freshness side tables from the cache belonging to
    /// the currently negotiated endpoint. Never manufacture a Goose message-count
    /// stamp from a directory row: its standard timestamp is only a provisional
    /// baseline until the first list/probe replaces it.
    fn seed_cached_directory(&self) {
        let Some((sessions, cwds)) = self.inner.cache.load_directory() else {
            return;
        };
        {
            let mut state = self.inner.state.lock();
            for (sid, cwd) in &cwds {
                state.session_cwds.insert(sid.clone(), cwd.clone());
            }
            for session in &sessions {
                if !session.updated_at.is_empty() {
                    state
                        .session_freshness
                        .insert(session.id.clone(), session.updated_at.clone());
                }
            }
        }
        self.inner.listener.on_sessions(sessions);
    }

    /// The store for a session, created on first use.
    fn store_for(&self, key: &str) -> Arc<TranscriptStore> {
        self.inner.hub.store(key)
    }

    /// Main-wire publication and invalidation pause during the deferred UI
    /// flush. Roam peers have independent endpoint identities and may proceed.
    fn endpoint_transition_blocks(&self, session_id: &str) -> bool {
        !session_id.starts_with(crate::session::ROAM_PREFIX)
            && self
                .inner
                .endpoint_transitioning
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Cache view owned by the session's endpoint. A missing peer is a fail-
    /// closed cache miss, not permission to read or write the main server's file
    /// under a Roam session id.
    fn cache_for_session(&self, session_id: &str) -> Option<Arc<CacheStore>> {
        if session_id.starts_with(crate::session::ROAM_PREFIX) {
            return self.peer_for_session(session_id).map(|peer| peer.cache_store());
        }
        Some(self.inner.cache.clone())
    }

    /// Claim the open/verification window. A live turn does not block this:
    /// that case takes the bind-only path, but a new prompt cannot slip between
    /// the paint and the replay's verification.
    fn claim_open(&self, key: &str) -> Option<u64> {
        let mut state = self.inner.state.lock();
        if state.opening.contains_key(key)
            || state.replaying.contains(key)
            || state.replay_admission_hold.contains(key)
            || state.backfill.get(key).is_some_and(|b| b.page.is_some())
        {
            return None;
        }
        let token = state.next_pending_id;
        state.next_pending_id += 1;
        let conn_gen = state.conn_gen;
        state.opening.insert(key.to_string(), (token, conn_gen));
        Some(token)
    }

    fn release_open(&self, key: &str, token: u64) {
        let mut state = self.inner.state.lock();
        if state.opening.get(key).map(|(candidate, _)| *candidate) == Some(token) {
            state.opening.remove(key);
        }
    }

    /// A session owns its notification stream while a turn, replay, or
    /// backfill page is active. Every prompt/open entry path uses this same
    /// predicate so none can write into a replay's store or scratch page.
    fn session_busy(&self, key: &str) -> bool {
        let state = self.inner.state.lock();
        state.in_flight.contains(key)
            || state.opening.contains_key(key)
            || state.replaying.contains(key)
            || state.replay_admission_hold.contains(key)
            || state.backfill.get(key).is_some_and(|b| b.page.is_some())
    }

    /// Reserve a prompt and its turn in one critical section. The page claim in
    /// `paging.rs` uses the same lock and checks the same gates; without this,
    /// a page can start after `session_busy` but before `in_flight` is inserted.
    fn reserve_prompt(&self, session: &str) -> bool {
        let mut state = self.inner.state.lock();
        if state.in_flight.contains(session)
            || state.opening.contains_key(session)
            || state.replaying.contains(session)
            || state.replay_admission_hold.contains(session)
            || state.backfill.get(session).is_some_and(|b| b.page.is_some())
        {
            return false;
        }
        state.in_flight.insert(session.to_string());
        state.incomplete.insert(session.to_string());
        true
    }

    /// The shared dispatch host (this core), for a connection.
    fn host(&self) -> Arc<dyn crate::session::DispatchHost> {
        self.inner
            .self_ref
            .get()
            .and_then(|weak| weak.upgrade())
            .expect("core self reference is set at construction")
    }

    /// Paint `session_id`'s saved transcript into its displayed `store`, ahead of
    /// the open that will verify it — unless the store is not ours to paint:
    ///
    /// - the client already shows it (an open of this same chat is under way, and
    ///   repainting would reset the paint mode that open armed);
    /// - a turn is being written into it (the store, not the file, is newest);
    /// - a load holds it (its rows are mid-replay; a rebuild from the file here
    ///   would leave the rest of that replay appended to the wrong rows).
    ///
    /// Authoritative, NOT provisional: the open that follows repaints with the
    /// mode it decides on, and `replace_rich` adopts that mode when the rows are
    /// identical.
    fn paint_saved(&self, store: &crate::transcript::TranscriptStore, session_id: &str) {
        if store.client_painted() && !store.is_empty() {
            return;
        }
        let owned = {
            let state = self.inner.state.lock();
            state.in_flight.contains(session_id)
                || state.opening.contains_key(session_id)
                || state.replaying.contains(session_id)
                || state.replay_admission_hold.contains(session_id)
                || state
                    .backfill
                    .get(session_id)
                    .is_some_and(|b| b.page.is_some())
        };
        if owned {
            return;
        }
        let Some(_slot) = store.try_begin_load() else {
            return;
        };
        if let Some((items, _, complete)) = self
            .cache_for_session(session_id)
            .and_then(|cache| cache.load_transcript(session_id))
        {
            // The file knows whether it reaches the start of the conversation,
            // so the "older messages" cursor is right from this first paint.
            store.set_server_more(!complete);
            store.replace_rich_cached(items, false);
        }
    }

    /// Decide how to paint a session's cached transcript and which wire load it
    /// owes. `force_replay` (see [`Core::refresh_session`]) ignores the cache as
    /// a source of truth. A cache is usable as a merge BASE only when it is
    /// settled (non-empty stamp: written from a complete store) and the store is
    /// not currently incomplete — a truncated base would anchor a bounded-tail
    /// merge in the wrong place and drift on every reopen.
    fn plan_cache_paint(&self, session_id: &str, force_replay: bool) -> crate::session::PaintPlan {
        if force_replay {
            // Full refresh is a staged rebuild, not a merge. The caller captures
            // the old store before this plan clears the provisional paint; the
            // on-disk cache remains available for rollback until the reply wins.
            return crate::session::PaintPlan {
                suppress: false,
                merge: false,
                keep: false,
                tail: crate::session::OPEN_TAIL,
                items: None,
                complete: false,
            };
        }
        let (listed, incomplete) = {
            let state = self.inner.state.lock();
            (
                state
                    .session_freshness
                    .get(session_id)
                    .cloned()
                    .unwrap_or_default(),
                state.incomplete.contains(session_id),
            )
        };
        let Some(cache) = self.cache_for_session(session_id) else {
            // No owning peer means no trustworthy cache identity. Ask for a
            // full replay rather than painting another endpoint's rows.
            return crate::session::PaintPlan {
                suppress: false,
                merge: false,
                keep: false,
                tail: crate::session::OPEN_TAIL,
                items: None,
                complete: false,
            };
        };
        crate::session::plan_paint(
            cache.as_ref(),
            session_id,
            &listed,
            force_replay,
            incomplete,
        )
    }

    /// Reset the per-chat state a fresh open/new starts from (desktop
    /// openSession/newChat: cancel any in-flight resync cycle). Turns and the
    /// pending queues are PER SESSION and deliberately survive: opening chat B
    /// must not clear chat A's in-flight turn or its queued prompts.
    ///
    /// `key` is the display id being opened, when there is one. Only ITS resync
    /// baseline is dropped: a global clear let opening B forget A's move test.
    fn reset_chat_state(&self, key: Option<&str>) {
        let mut state = self.inner.state.lock();
        state.resync_ticks = 0;
        // A new chat has no id yet: leave other sessions' pending remote
        // touches alone.
        if let Some(key) = key {
            state.sync_stamps.remove(key);
            state.touched_during_turn.remove(key);
        }
        state.touch_gen += 1; // stale debounces no-op
    }


    /// Resolve a session's real cwd: last-known (session/list / previous
    /// open) → `_goose/unstable/session/info` probe → the user's working dir.
    /// Never guess (CONTRACT §4 footgun note).
    fn resolve_cwd(&self, session_id: &str) -> String {
        self.resolve_cwd_impl(session_id, true)
    }

    /// Resolve a session cwd for a hidden tool host. Unlike an ordinary main
    /// session open, this must never invent a cwd from `last_config`: each
    /// target session needs its own authoritative path.
    pub(crate) fn resolve_cwd_for_hidden(&self, session_id: &str) -> String {
        self.resolve_cwd_impl(session_id, false)
    }

    fn resolve_cwd_impl(&self, session_id: &str, allow_config_fallback: bool) -> String {
        if let Some(cwd) = self
            .inner
            .state
            .lock()
            .session_cwds
            .get(session_id)
            .cloned()
        {
            if !cwd.is_empty() {
                return cwd;
            }
        }

        // A Roam session belongs to its peer, never to whichever main wire is
        // currently connected. Use the peer's own cwd map and RPC endpoint;
        // passing the display id is intentional: RoamPeer strips its namespace
        // at the transport boundary.
        let peer = self.peer_for_session(session_id);
        if let Some(peer) = peer.as_ref() {
            if let Some(cwd) =
                crate::session::ChatEndpoint::session_cwd(peer.as_ref(), session_id)
            {
                if !cwd.is_empty() {
                    return cwd;
                }
            }
        }
        let owner: Option<Arc<dyn crate::spine::RpcConn>> = match peer {
            Some(peer) => Some(peer),
            None => self
                .inner
                .conn
                .lock()
                .clone()
                .map(|conn| conn as Arc<dyn crate::spine::RpcConn>),
        };
        if let Some(owner) = owner {
            // A plain ACP endpoint has no `_goose/unstable/session/info`.
            // Prefer the session/list cwd checked above; only when that is
            // unavailable use the last-known configured cwd rather than issuing
            // a rejected probe.
            if !owner.supports_goose() {
                return if session_id.starts_with(crate::session::ROAM_PREFIX)
                    || !allow_config_fallback
                {
                    String::new()
                } else {
                    self.inner
                        .state
                        .lock()
                        .last_config
                        .as_ref()
                        .map(|config| config.cwd.clone())
                        .unwrap_or_default()
                };
            }
            let probe = owner.rpc(
                "_goose/unstable/session/info",
                json!({ "sessionId": session_id }),
            );
            if let Ok(reply) = probe {
                if let Some(cwd) = reply.pointer("/session/cwd").and_then(Value::as_str) {
                    if !cwd.is_empty() {
                        self.inner
                            .state
                            .lock()
                            .session_cwds
                            .insert(session_id.to_string(), cwd.to_string());
                        return cwd.to_string();
                    }
                }
            }
        }
        if session_id.starts_with(crate::session::ROAM_PREFIX) || !allow_config_fallback {
            return String::new();
        }
        self.inner
            .state
            .lock()
            .last_config
            .as_ref()
            .map(|config| config.cwd.clone())
            .unwrap_or_default()
    }

    // -- prompt / config plumbing --------------------------------------------

    fn try_send_prompt_for(
        &self,
        session: &str,
        prompt: Prompt,
        files: Vec<crate::attachments::UploadedFile>,
        expect: Option<SendExpect>,
    ) -> Result<(), (Prompt, Vec<crate::attachments::UploadedFile>, Option<SendExpect>)> {
        if let Some(exp) = &expect {
            if exp.session_id != session {
                // A mis-keyed queue entry: drop it rather than route it to a
                // different chat.
                return Ok(());
            }
        }
        let Some(owner) = self.owner_for(session) else {
            return Err((prompt, files, expect));
        };
        if crate::hidden::is_advisor_command(&prompt) && files.is_empty() {
            // Local commands do not create an ACP turn, so do not reserve one.
            if self.session_busy(session) || !owner.accepts_prompt() {
                return Err((prompt, files, expect));
            }
            self.run_local_command(&owner, session, &prompt);
            return Ok(());
        }
        // Reserve the turn and check the replay/page gates atomically. Park
        // until the shared cleanup flushes if another writer won the race.
        if !owner.accepts_prompt() || !self.reserve_prompt(session) {
            return Err((prompt, files, expect));
        }
        self.spawn_prompt(owner, session.to_string(), prompt, files);
        Ok(())
    }

    /// Handle a Grouse-local slash command before it reaches goose. Returns the
    /// prompt's fate without sending anything to the wire.
    ///
    /// The client set its busy state when it sent this prompt and clears it on a
    /// run end — goose saw nothing here, so end the "turn" explicitly.
    fn run_local_command(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        session: &str,
        prompt: &Prompt,
    ) {
        debug_assert!(crate::hidden::is_advisor_command(prompt));
        self.run_manual_advisor_review(owner, session);
        self.inner
            .listener
            .on_run_ended(session.to_string(), "end_turn".to_string());
    }

    /// Park a prompt until the displayed chat's owner can accept it.
    fn queue_prompt(&self, prompt: Prompt, files: Vec<crate::attachments::UploadedFile>, expect: Option<SendExpect>) {
        let mut state = self.inner.state.lock();
        let id = state.next_pending_id.to_string();
        state.next_pending_id += 1;
        let key = expect
            .as_ref()
            .map(|e| e.session_id.clone())
            .or_else(|| self.active_session_id())
            .unwrap_or_default();
        state
            .pending
            .entry(key)
            .or_default()
            .push_back(PendingIntent::SendPrompt(prompt, files, expect, id));
    }

    fn try_set_config(&self, config_id: String, value: String) -> Result<(), (String, String)> {
        match self.active_session_id() {
            Some(display) => self.try_set_config_for(&display, config_id, value),
            None => Err((config_id, value)),
        }
    }

    /// The same for a NAMED session, so a pick parked while its link was down
    /// lands on the chat it was chosen in even if the user has moved on since.
    fn try_set_config_for(
        &self,
        session: &str,
        config_id: String,
        value: String,
    ) -> Result<(), (String, String)> {
        let Some(owner) = self.owner_for(session) else {
            return Err((config_id, value));
        };
        if !owner.accepts_prompt() {
            return Err((config_id, value));
        }
        self.spawn_set_config(owner, session.to_string(), config_id, value);
        Ok(())
    }

    fn spawn_prompt(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        session_id: String,
        prompt: Prompt,
        files: Vec<crate::attachments::UploadedFile>,
    ) {
        self.spawn_prompt_inner(owner, session_id, prompt, files, true);
    }

    /// `echo` draws the prompt's own row at send time. FALSE for the advisor's follow-up: its
    /// text is the notes again, and the notes are already rows.
    ///
    /// The outbound image policy decodes, resizes and re-encodes every image —
    /// hundreds of milliseconds per photo — so it runs on the runtime, never the
    /// caller's thread (clients call this from their UI thread; grouse#53). The
    /// session is marked busy synchronously, BEFORE that work is queued, so a
    /// second send (a double-tap on Send) is parked behind this turn instead of
    /// racing the rescale and starting a second one.
    fn spawn_prompt_inner(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        session_id: String,
        prompt: Prompt,
        files: Vec<crate::attachments::UploadedFile>,
        echo: bool,
    ) {
        {
            let mut state = self.inner.state.lock();
            state.in_flight.insert(session_id.clone());
            state.incomplete.insert(session_id.clone());
        }
        // Only an image that the policy would actually process is worth a hop
        // through the runtime: for text (and when rescaling is off) send now,
        // keeping cancel/steer ordering unchanged.
        let work = self
            .inner
            .image_rescale
            .load(std::sync::atomic::Ordering::Relaxed)
            && prompt
                .blocks
                .iter()
                .any(|b| matches!(b, crate::PromptBlock::Image { .. }));
        if !work {
            self.send_prompt_now(owner, session_id, prompt, files, echo);
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            // Runs before the echo and the wire payload so both carry the same
            // rescaled bytes.
            let prompt = core.apply_image_policy(prompt);
            core.send_prompt_now(owner, session_id, prompt, files, echo);
        });
    }

    /// The rest of a send, after the image policy has run on the runtime: echo,
    /// mark the turn's start, and put `session/prompt` on the wire.
    fn send_prompt_now(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        session_id: String,
        prompt: Prompt,
        files: Vec<crate::attachments::UploadedFile>,
        echo: bool,
    ) {
        let params = crate::session::prompt_params(&prompt, &owner.wire_id(&session_id));
        let core = self.clone();
        let store = self.store_for(&session_id);
        let key = session_id.clone();
        let summary_key = session_id.clone();
        // Local echo of the prompt. goose does NOT send a `user_message_chunk`
        // for a prompt WE sent: the prompt next crosses the wire in a later
        // `session/load` replay. The echo lands here, at the send, so exactly
        // one row appears per prompt that reaches the wire. The item now
        // carries the images themselves, so the row shows the pixels from send
        // time without any client-side pixel matching. An attachment-only
        // prompt still gets a row, with an empty caption.
        let text = crate::prompt_text(&prompt);
        let attachments = crate::prompt_attachments(&prompt);
        let images = crate::prompt_image_uris(&prompt);
        let echo_done = echo && (text.is_some() || attachments > 0 || !images.is_empty());
        if echo_done {
            store.echo_prompt(
                text.as_deref().unwrap_or(""),
                attachments,
                files,
                images,
            );
        }
        // A new turn's runs are a fresh worklist for the summarizer, and its
        // live-label budget starts empty (a run id is unique per turn, so this
        // is housekeeping rather than correctness).
        {
            let mut state = self.inner.state.lock();
            state.turn_runs.remove(&session_id);
            state.label_attempts.clear();
            state.label_last.clear();
            state.label_counts.clear();
        }
        // The ask THIS turn answers, captured at send: the transcript's "last user message" is
        // wrong the moment someone types mid-turn, and the review measured "unfinished work"
        // against it (2026-12-01).
        if let Some(ask) = text.clone() {
            self.inner
                .state
                .lock()
                .turn_ask
                .insert(session_id.clone(), ask);
        }
        // Where this turn starts. Taken AFTER the echo, so the prompt's own row is not part of
        // what the turn produced.
        let mark = store.mark();
        self.inner
            .state
            .lock()
            .turn_mark
            .insert(session_id.clone(), mark);
        {
            let mut state = self.inner.state.lock();
            // A marker left by a remote touch before an earlier turn ended is
            // stale now: this is a NEW local turn with its own stamp story.
            state.touched_during_turn.remove(&session_id);
            // `in_flight` / `incomplete` were set synchronously in
            // `spawn_prompt_inner`, before the image policy was queued.
        }
        let displayed = self
            .inner
            .hub
            .displayed_key()
            .unwrap_or_else(|| "<none>".to_string());
        self.note(format!(
            "send {session_id} wire={} displayed={} held={} items={} echoed={}",
            owner.wire_id(&session_id),
            displayed,
            store.emissions_held(),
            store.len(),
            echo_done
        ));
        let summary_owner = owner.clone();
        crate::roam::runtime().spawn(async move {
            let result = owner.request("session/prompt", params).await;
            core.note(match &result {
                Ok(_) => format!("reply {key} ok"),
                Err(error) => format!("reply {key} ERR {error}"),
            });
            core.on_turn_ended(&key, result);
            // The turn's own record, taken when it sealed. Both passes below read it instead of
            // the live state: `on_turn_ended` drains the queue, so by now the state may already
            // belong to the next turn (this is why a queued send left reviews with no runs).
            let snapshot = core.inner.state.lock().turn_review.remove(&key);
            // Review it if this is a dev chat and the advisor is on.
            core.spawn_advisor_review(summary_owner.clone(), summary_key.clone(), snapshot.clone());
            // Then rewrite its tool runs' labels (issue #13), after the reply and
            // on a hidden session on the SAME connection, so it costs the user no
            // latency. The ask rides along: a label names what the step did FOR
            // the request, and the thinking alone does not always say it.
            let (runs, ask) = snapshot
                .map(|turn| (turn.runs, turn.ask))
                .unwrap_or_default();
            core.spawn_run_summaries(summary_owner, summary_key, runs, ask);
        });
    }

    /// The agent answers the advisor NOW, in one new turn of its own.
    ///
    /// `session/prompt` is the only thing ACP can carry text in and it is always a USER message,
    /// so that is what this is on the wire — the user asked for exactly that: the advisor comes
    /// back at the end without them typing anything. It is made invisible instead of disguised:
    /// the text starts with `advisor::FOLLOWUP_MARKER`, nothing is echoed locally, and the store
    /// drops any user row that starts with the marker (at send and on every replay), so the chat
    /// reads as the advisor's notes and then the agent's answer. The server's history does hold
    /// a user message it did not get from a person; that is the cost of immediacy, and it is
    /// stated rather than hidden (docs/ADVISOR.md).
    ///
    /// Nothing to answer, or no answer worth a turn (only `nit`s), costs nothing. A chat that is
    /// busy keeps its notes pending and retries when the turn ends (`finish_turn`), so a review
    /// that lands mid-turn still gets addressed instead of dropped.
    fn maybe_follow_up(&self, key: &str) {
        let (owner, notes) = {
            let mut state = self.inner.state.lock();
            if !state.advisor || state.in_flight.contains(key) {
                return;
            }
            let is_dev = state
                .session_modes
                .get(key)
                .is_some_and(|mode| mode == crate::session::DEV_MODE);
            let pressed = state.advisor_notes.get(key).is_some_and(|notes| {
                notes.iter().any(|note| {
                    note.severity.eq_ignore_ascii_case("blocker")
                        || note.severity.eq_ignore_ascii_case("concern")
                })
            });
            if !is_dev || !pressed || state.advisor_followup.contains(key) {
                return;
            }
            let notes = state.advisor_notes.remove(key).unwrap_or_default();
            state.advisor_followup.insert(key.to_string());
            (self.owner_for(key), notes)
        };
        let Some(owner) = owner else {
            // Nothing to send it through (not connected, or the peer is down): keep the notes
            // for the next chance rather than spending them on nothing.
            let mut state = self.inner.state.lock();
            state.advisor_followup.remove(key);
            state.advisor_notes.insert(key.to_string(), notes);
            return;
        };
        if !owner.accepts_prompt() {
            let mut state = self.inner.state.lock();
            state.advisor_followup.remove(key);
            state.advisor_notes.insert(key.to_string(), notes);
            return;
        }
        if !self.reserve_prompt(key) {
            // A replay/page won the reservation race. Put the notes back so the
            // next turn-end retry can answer them; never turn them into a prompt
            // that silently disappears.
            let mut state = self.inner.state.lock();
            state.advisor_followup.remove(key);
            state.advisor_notes.insert(key.to_string(), notes);
            return;
        }
        self.note(format!(
            "advisor {key}: the agent answers {} notes in a follow-up turn",
            notes.len()
        ));
        self.spawn_prompt_inner(
            owner,
            key.to_string(),
            Prompt {
                blocks: vec![PromptBlock::Text {
                    text: crate::advisor::followup_prompt(&notes),
                }],
            },
            Vec::new(),
            false,
        );
    }

    /// A turn finished on `key`'s connection. One path for every transport:
    /// finalize the transcript, persist with the incomplete rule, re-baseline
    /// the resync stamp, then drain the queue.
    ///
    /// `clean` is false when the prompt failed (including a dropped wire): the
    /// store's tail is then partial, so the cache is written with an empty
    /// stamp and the next open full-replays instead of trusting it.
    fn on_turn_ended(&self, key: &str, result: Result<Value, crate::spine::AcpError>) {
        let (stop, clean) = match &result {
            Ok(reply) => (
                reply
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                true,
            ),
            Err(error) => {
                // No stable error event exists; surface the failure as the
                // turn's end so the UI clears in-flight state and the queue
                // drains (the desktop wedged here before).
                eprintln!("grouse-core: session/prompt failed: {error}");
                ("error".to_string(), false)
            }
        };
        // The reply is authoritative as well, so whatever run id is STILL
        // recorded for this chat is over: recording it here means a later touch
        // repeating that id cannot re-arm a finished turn. (The run-end
        // notification usually arrives first and records it itself.)
        if clean {
            let mut state = self.inner.state.lock();
            if let Some(ended) = state.active_runs.remove(key) {
                state.ended_runs.insert(key.to_string(), ended);
            }
        }
        if !self.finish_turn(key, &stop, clean) {
            // Another end signal closed this turn first (goose's run-end
            // notification, or the wire dying). The prompt reply still moves
            // the server's own stamp, so re-baseline it — but do not end a
            // NEWER turn that may have started in the meantime.
            self.refresh_stamp(key, true);
        }
    }
    /// One line in the turn log (see [`CoreState::turn_log`]).
    fn note(&self, line: impl AsRef<str>) {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let ms = START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis();
        let mut state = self.inner.state.lock();
        if state.turn_log.len() >= 80 {
            state.turn_log.pop_front();
        }
        state.turn_log.push_back(format!("{ms:>7}ms  {}", line.as_ref()));
    }

    /// End `key`'s turn if one is live; returns whether it was.
    ///
    /// goose sends TWO independent "this run is over" signals — the
    /// `activeRunId: null` `session_info_update`, emitted *before* it answers
    /// `session/prompt`, and then the response itself. Either one is
    /// sufficient, and whichever arrives first does the work: on roam, the
    /// response was observed failing to arrive at all while the rest of the
    /// stream stayed healthy, which left the app showing "thinking" (and its
    /// composer queued) until the user pressed Stop.
    ///
    /// Callers must treat `false` as "nothing to do", never as "retry": the
    /// peer in flight is a different turn's.
    fn finish_turn(&self, key: &str, stop: &str, clean: bool) -> bool {
        let (ignored, remote_touched) = {
            let mut state = self.inner.state.lock();
            // The turn is over: its ask and its mark are consumed by the review snapshot below,
            // so a later turn cannot be measured against them. (Taken below, after the seal:
            // reading them here, before the store is final, is what made every review claim the
            // turn produced no reply — 2026-12-02.)
            // Consume the "someone else edited this chat while we were
            // streaming" marker. Its rows are not in our store, so this turn
            // must NOT be allowed to declare the cache current (below).
            let remote_touched = state.touched_during_turn.remove(key);
            let ignored = if !state.in_flight.remove(key) {
                // A CLEAN end still means "this chat's transcript is settled". The
                // turn can be released before its reply arrives (`turn_lost` marks
                // the chat incomplete), and if only the release path could clear
                // that flag it stayed set for the life of the process — every open
                // then took the full provisional replay of the whole chat.
                if clean {
                    state.incomplete.remove(key);
                }
                // The turn was already released (or never registered): whatever
                // ended it now cannot tell the client, which is exactly the state
                // that leaves a chat saying "working". Recorded with the keys,
                // because a key that never matched is the other way this breaks.
                Some(format!(
                    "in_flight={:?} runs={:?}",
                    state.in_flight, state.active_runs
                ))
            } else {
                if clean {
                    state.incomplete.remove(key);
                } else {
                    state.incomplete.insert(key.to_string());
                }
                None
            };
            (ignored, remote_touched)
        };
        if let Some(detail) = ignored {
            self.note(format!("finish {key} stop={stop} IGNORED (no turn in flight) {detail}"));
            return false;
        }
        // Persist BEFORE announcing: the store is a settled snapshot at this
        // instant, and the client's RunEnded handler may immediately start a
        // queued follow-up (whose prompt re-marks this chat in flight and would
        // make an otherwise-clean cache look truncated).
        self.note(format!("finish {key} stop={stop} clean={clean} -> run_ended"));
        // Each stage is named in the log: a turn that ends on the wire but never
        // reaches the client has to be pinpointed to the step that stopped, not
        // guessed at (a task that panics here is otherwise silent).
        self.note("  stage: sealing");
        self.store_for(key).seal_turn();
        self.note("  stage: sealed");
        // The turn is final RIGHT HERE — sealed, and before `flush_pending` can start a queued
        // one — so this is the only moment its ask, its reply and its mid-turn messages can be
        // read together without racing the next turn.
        {
            let ((ask, mark, runs), epoch, followup) = {
                let mut state = self.inner.state.lock();
                (
                    (
                        state.turn_ask.remove(key).unwrap_or_default(),
                        state.turn_mark.remove(key).flatten(),
                        // Taken here for the same reason: a queued prompt clears this list at send.
                        state.turn_runs.remove(key).unwrap_or_default(),
                    ),
                    state.advisor_epoch.get(key).copied().unwrap_or(0),
                    // Consumed at SEAL: after this line the flag means "no follow-up is
                    // running", so a reader's send can never cancel their own turn.
                    state.advisor_followup.remove(key),
                )
            };
            let (reply, steers) = self.store_for(key).turn_texts_since(mark.as_deref());
            let snapshot = TurnSnapshot {
                ask,
                reply,
                steers,
                runs,
                epoch,
                followup,
            };
            let mut state = self.inner.state.lock();
            state.turn_review.insert(key.to_string(), snapshot.clone());
            // Kept past the automatic review's `turn_review.remove`: the
            // Grouse-local `/advisor` command reviews the LAST completed turn.
            state.last_turn_review.insert(key.to_string(), snapshot);
        }
        if remote_touched {
            self.save_cache_unstamped(key);
        } else {
            self.save_cache_for(key);
        }
        self.note("  stage: cached");
        let announced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.store_for(key).announce_run_ended(stop);
        }));
        if announced.is_err() {
            self.note("  stage: announce PANICKED");
        } else {
            self.note("  stage: announced");
        }
        // Re-baseline the resync stamp from the server after OUR OWN turn. The
        // server also emits a run-end `session_info_update`, and its debounced
        // probe otherwise sees a moved (updatedAt, messageCount) against the
        // stamp captured at open time and replays the whole session in place —
        // a full-history reload of the turn we just streamed (painful on a
        // long chat). Recording the post-turn stamp here makes that probe a
        // no-op while a genuine remote change still differs and resyncs.
        if remote_touched {
            // The stamp we would probe now belongs to BOTH our turn and the
            // remote edit. Re-baselining on it would make the later move test
            // see no change and drop the remote rows. Keep the old baseline
            // and re-arm the debounced resync now that our turn released the
            // transcript gate (touch heartbeat blocked while in_flight).
            self.note(format!("finish {key}: remote touch during turn — re-arming resync"));
            let gen = {
                let mut state = self.inner.state.lock();
                state.resync_ticks = 4;
                state.touch_gen += 1;
                state.touch_gen
            };
            let core = self.clone();
            let key = key.to_string();
            crate::roam::runtime().spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                core.on_touch_debounced(gen, key);
            });
        } else {
            self.refresh_stamp(key, true);
        }
        self.flush_pending();
        // A review that landed while the chat was busy left its notes waiting; the turn that
        // held them up has just released, so this is the first moment they can be answered.
        self.maybe_follow_up(key);
        true
    }

    /// Drain pending intents. Turns are concurrent PER SESSION, so this starts
    /// one prompt for every session whose owner is ready and idle — a turn in
    /// chat A must not hold chat B's queued prompt (they may be different
    /// connections).
    fn flush_pending(&self) {
        // Global intents first: config has no session, and an orphan prompt
        // (typed before any chat bound) binds to whatever is displayed now.
        loop {
            let intent = {
                let mut state = self.inner.state.lock();
                let Some(q) = state.pending.get_mut("") else { break };
                let Some(intent) = q.pop_front() else {
                    state.pending.remove("");
                    break;
                };
                if q.is_empty() {
                    state.pending.remove("");
                }
                intent
            };
            match intent {
                PendingIntent::SetConfig(config_id, value) => {
                    if let Err((config_id, value)) = self.try_set_config(config_id, value) {
                        self.requeue("", PendingIntent::SetConfig(config_id, value));
                        break;
                    }
                }
                PendingIntent::SendPrompt(prompt, files, expect, id) => {
                    let target = expect
                        .as_ref()
                        .map(|exp| exp.session_id.clone())
                        .or_else(|| self.active_session_id());
                    let Some(target) = target else {
                        self.requeue("", PendingIntent::SendPrompt(prompt, files, expect, id));
                        break;
                    };
                    if let Err((prompt, files, expect)) =
                        self.try_send_prompt_for(&target, prompt, files, expect)
                    {
                        self.requeue("", PendingIntent::SendPrompt(prompt, files, expect, id));
                        break;
                    }
                }
                PendingIntent::OpenSession { session_id, force } => {
                    self.start_queued_open("", session_id, force);
                }
            }
        }

        // One prompt per session, for every session that can take it. A session
        // whose owner is not ready (or is still running) stays parked.
        let keys: Vec<String> = {
            let state = self.inner.state.lock();
            state
                .pending
                .keys()
                .filter(|key| !key.is_empty())
                .cloned()
                .collect()
        };
        for key in keys {
            let intent = {
                let mut state = self.inner.state.lock();
                let Some(q) = state.pending.get_mut(&key) else {
                    continue;
                };
                let Some(intent) = q.pop_front() else {
                    state.pending.remove(&key);
                    continue;
                };
                if q.is_empty() {
                    state.pending.remove(&key);
                }
                intent
            };
            match intent {
                PendingIntent::SendPrompt(prompt, files, expect, id) => {
                    if let Err((prompt, files, expect)) =
                        self.try_send_prompt_for(&key, prompt, files, expect)
                    {
                        self.requeue(&key, PendingIntent::SendPrompt(prompt, files, expect, id));
                    }
                }
                // Config intents parked for a chat go back to THAT chat, so a
                // pick made before its link dropped cannot land on whatever is
                // on screen when the link returns.
                PendingIntent::SetConfig(config_id, value) => {
                    if let Err((config_id, value)) =
                        self.try_set_config_for(&key, config_id, value)
                    {
                        self.requeue(&key, PendingIntent::SetConfig(config_id, value));
                    }
                }
                PendingIntent::OpenSession { session_id, force } => {
                    self.start_queued_open(&key, session_id, force);
                }
            }
        }
    }

    /// Park an explicit open until the session's replay/page and turn are idle.
    /// Repeated taps coalesce; a forced refresh remains forced if a quick open
    /// arrives later. The queued open repaints the cache when it actually runs,
    /// so a client-side shelf cannot survive as a stale substitute for it.
    fn queue_open(&self, session_id: String, force: bool) {
        let mut state = self.inner.state.lock();
        let queue = state.pending.entry(session_id.clone()).or_default();
        if let Some(PendingIntent::OpenSession { force: existing, .. }) = queue
            .iter_mut()
            .find(|intent| matches!(intent, PendingIntent::OpenSession { session_id: id, .. } if id == &session_id))
        {
            *existing |= force;
            return;
        }
        queue.push_back(PendingIntent::OpenSession { session_id, force });
    }

    fn start_queued_open(&self, key: &str, session_id: String, force: bool) {
        if self.session_busy(&session_id) {
            let requeue_key = if key.is_empty() {
                session_id.clone()
            } else {
                key.to_string()
            };
            self.requeue(
                &requeue_key,
                PendingIntent::OpenSession { session_id, force },
            );
            return;
        }
        // A deferred open may be the first authoritative paint after Android
        // restored its shelf. Force the cache paint even when the rows happen
        // to be identical; the shelf is not allowed to win that comparison.
        self.inner.hub.store(&session_id).mark_unpainted();
        if force {
            self.refresh_session(session_id, RefreshMode::Full);
        } else {
            self.open_session(session_id);
        }
    }

    /// Put an intent back at the FRONT of its queue (the next flush retries it).
    fn requeue(&self, key: &str, intent: PendingIntent) {
        self.inner
            .state
            .lock()
            .pending
            .entry(key.to_string())
            .or_default()
            .push_front(intent);
    }

    /// Persist the accumulated transcript under the current session's
    /// updatedAt (the freshness check on the next open).
    ///
    /// An INCOMPLETE store (a turn in flight, or one that ended in error after a
    /// dropped wire) is written with an EMPTY stamp: the content is still worth
    /// painting instantly, but it must never compare equal to the server's
    /// `updatedAt` and suppress the replay that would complete it.
    fn save_cache(&self) {
        if let Some(session_id) = self.active_session_id() {
            self.save_cache_for(&session_id);
        }
    }

    /// Persist one session's store. The store is keyed by display id, so the
    /// rows can never be filed under another chat.
    fn save_cache_for(&self, session_id: &str) {
        self.save_cache_for_inner(session_id, false);
    }

    /// Persist the rows WITHOUT touching freshness.
    ///
    /// A client-only row (an advisor note) exists nowhere else: the server never saw
    /// it, so no replay can bring it back. The cache is written at turn end, which is
    /// BEFORE the review that raises the note, so without this call no cache has ever
    /// contained one — and the first repaint from cache (a reopen, a restart, a
    /// resync merge) deletes it. The stamp stays exactly what the turn end decided:
    /// a note landing later says nothing about whether the server's rows moved.
    pub(crate) fn save_cache_keeping_stamp(&self, session_id: &str) {
        let Some(cache) = self.cache_for_session(session_id) else {
            return;
        };
        let stamp = cache
            .load_transcript(session_id)
            .map(|(_, stamp, _)| stamp)
            .unwrap_or_default();
        let store = self.store_for(session_id);
        let items = store.rich_transcript();
        let complete = !store.server_more();
        cache.save_transcript(session_id, &items, &stamp, complete);
    }

    /// Persist the rows but refuse the current `updatedAt` stamp. Used when a
    /// remote edit landed during our turn: the rows are worth painting, but the
    /// cache must not claim to be current, or the remote rows would never load.
    fn save_cache_unstamped(&self, session_id: &str) {
        self.save_cache_for_inner(session_id, true);
    }

    fn save_cache_for_inner(&self, session_id: &str, unstamped: bool) {
        let Some(cache) = self.cache_for_session(session_id) else {
            return;
        };
        let store = self.store_for(session_id);
        let items = store.rich_transcript();
        // A cache that does not reach the conversation's origin is still a
        // useful paint, but the next open must know to page for the rest
        // (docs/TRANSCRIPT_MODEL.md, "Windows"). Bounded replay + background
        // fill is exactly when that happens.
        let complete = !store.server_more();
        let (incomplete, freshness) = {
            let state = self.inner.state.lock();
            (
                state.incomplete.contains(session_id),
                state
                    .session_freshness
                    .get(session_id)
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        // The stamp is the freshness token (a message count) the store was
        // last verified against; empty means "not settled, never trust it".
        let stamp = if unstamped || incomplete { "" } else { &freshness };
        cache.save_transcript(session_id, &items, stamp, complete);
    }

    #[cfg(test)]
    fn on_sessions_reply(&self, reply: Value) {
        let conn = self.inner.conn.lock().clone();
        let (gen, goose) = match conn {
            Some(conn) => (conn.generation(), conn.supports_goose()),
            None => (self.inner.state.lock().conn_gen, false),
        };
        self.on_sessions_reply_for_gen(reply, gen, goose);
    }

    /// Publish a list only if the connection that fetched it is still current.
    /// `goose` is captured with that connection; never re-read the current
    /// endpoint's capabilities while an old reply is in flight.
    fn on_sessions_reply_for_gen(&self, reply: Value, gen: u64, goose: bool) {
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        if self
            .inner
            .endpoint_transitioning
            .load(std::sync::atomic::Ordering::SeqCst)
            || self.inner.state.lock().conn_gen != gen
        {
            return;
        }
        let (mut sessions, cwds, updated) =
            crate::session::parse_sessions_for_endpoint(&reply, goose);
        // The main wire owns RAW ids only. A row that starts with the roam
        // namespace is indistinguishable from a peer chat downstream, where it
        // would hijack routing (and a client could open it on a peer that does
        // not exist). Drop the row AND its cwd/stamp side tables, then say so:
        // a server sending these is either confused or trying to steer us.
        let rejected: Vec<String> = sessions
            .iter()
            .map(|session| session.id.as_str())
            .chain(cwds.iter().map(|(sid, _)| sid.as_str()))
            .chain(updated.iter().map(|(sid, _)| sid.as_str()))
            .filter(|sid| sid.starts_with(crate::session::ROAM_PREFIX))
            .map(|sid| sid.to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        sessions.retain(|session| !session.id.starts_with(crate::session::ROAM_PREFIX));
        let cwds: Vec<_> = cwds
            .into_iter()
            .filter(|(sid, _)| !sid.starts_with(crate::session::ROAM_PREFIX))
            .collect();
        // `updated` (the list's `updatedAt`s) is only scanned for rejected ids:
        // it is display data, not the freshness baseline (the count is).
        for sid in &rejected {
            eprintln!("grouse-core: ignored roam-namespaced id {sid} in main session/list");
        }
        let rejected_alert = rejected.first().map(|first| {
            format!(
                "ignored {} roam-namespaced session id(s) from the main server (first: {first})",
                rejected.len()
            )
        });
        // Modes arrive out of band (`{"dev": [ids], "chat": [ids]}`) only after
        // a complete, proven mode walk. A row that carries its own mode tag is
        // stronger evidence and is not overwritten by the filtered walk.
        if let Some(modes) = reply.get("modes").and_then(Value::as_object) {
            for session in &mut sessions {
                if session.mode.is_some() {
                    continue;
                }
                for (mode, ids) in modes {
                    let claims = ids.as_array().is_some_and(|ids| {
                        ids.iter().any(|id| id.as_str() == Some(session.id.as_str()))
                    });
                    if claims {
                        session.mode = Some(mode.clone());
                        break;
                    }
                }
            }
        }
        if let Some(project_tags) = reply.get("projectTags").and_then(Value::as_object) {
            let claims: HashMap<String, String> = project_tags
                .iter()
                .filter_map(|(id, project)| {
                    Some((id.clone(), project.as_str()?.to_string()))
                })
                .collect();
            crate::session::apply_project_claims(&mut sessions, &claims);
        }
        for session in &mut sessions {
            // Absence of a proven mode claim is not proof of chat. In particular
            // an ignored filter must never turn every row into a dev chat (or a
            // normal chat) just to make the sidebar look populated.
            if session.mode.is_none() {
                session.mode = Some(crate::session::UNKNOWN_MODE.to_string());
            }
            // Remembered, not just reported: the advisor's trigger is the END OF A
            // TURN, which is long after the list that taught us the mode.
            if let Some(mode) = &session.mode {
                self.inner
                    .state
                    .lock()
                    .session_modes
                    .insert(session.id.clone(), mode.clone());
            }
            session.has_new = self.inner.hub.has_new(&session.id);
        }
        {
            let mut state = self.inner.state.lock();
            state.sessions = sessions.clone();
            for (sid, cwd) in cwds.clone() {
                state.session_cwds.insert(sid, cwd);
            }
            // Goose uses its message count. Plain ACP falls back to the
            // standard last-activity timestamp when no count was supplied.
            for session in &sessions {
                let token = crate::session::freshness_token_for_session(
                    session.message_count,
                    &session.updated_at,
                    goose,
                );
                if !token.is_empty() {
                    state.session_freshness.insert(session.id.clone(), token);
                }
            }
        }
        // A plain session/list is the authoritative freshness source when no
        // session/info probe exists. Restamp only a non-empty active transcript;
        // never let an empty background store delete a useful cache.
        if let Some(key) = self.active_session_id() {
            let plain = self
                .owner_for(&key)
                .is_some_and(|owner| !owner.supports_goose());
            if plain && !self.store_for(&key).is_empty() {
                self.save_cache_for(&key);
            }
        }
        // The drawer's names + cwds persist so a cold start renders them
        // before the first session/list round trip.
        let cwds_map: std::collections::BTreeMap<String, String> = cwds.iter().cloned().collect();
        self.inner.cache.save_directory(&sessions, &cwds_map);
        drop(_endpoint_guard);
        // Do not invoke UI callbacks while holding the endpoint transition lock.
        if let Some(message) = rejected_alert {
            self.alert(message);
        }
        self.inner.listener.on_sessions(sessions);
    }

    /// Record either an authoritative full session/new|load list or a partial
    /// update. A full empty list is known state and clears the old per-chat
    /// picker/model; a partial empty update is a no-op.
    fn record_session_config(&self, key: &str, options: &[ConfigOption], full: bool) {
        if key.is_empty() {
            return;
        }
        let parsed = model_from_config(options);
        let mut state = self.inner.state.lock();
        if full {
            state.session_configs.insert(key.to_string(), options.to_vec());
            state.session_config_known.insert(key.to_string());
            if let Some((provider, model)) = parsed {
                state.session_models.insert(key.to_string(), (provider, model));
            } else {
                state.session_models.remove(key);
            }
            return;
        }
        if !options.is_empty() {
            merge_config_options(
                state.session_configs.entry(key.to_string()).or_default(),
                options.to_vec(),
            );
            state.session_config_known.insert(key.to_string());
        }
        if let Some((provider, model)) = parsed {
            let entry = state.session_models.entry(key.to_string()).or_default();
            if provider.is_some() {
                entry.0 = provider;
            }
            if model.is_some() {
                entry.1 = model;
            }
        }
    }

    /// Apply a config reply to its owning chat. Full replies replace the
    /// visible snapshot; partial updates merge into it.
    pub(crate) fn apply_config(&self, key: &str, options: Vec<ConfigOption>, full: bool) {
        self.record_session_config(key, &options, full);
        if self.inner.hub.is_displayed(key) {
            self.on_config_update(options, full);
        }
    }

    /// Re-emit the config options last reported for `key` — the session's own
    /// provider / model / thinking effort, for the picker. No-op when this
    /// process has never seen a config list for the chat.
    pub(crate) fn emit_session_config(&self, key: &str) {
        let (known, options) = {
            let state = self.inner.state.lock();
            (
                state.session_config_known.contains(key),
                state.session_configs.get(key).cloned().unwrap_or_default(),
            )
        };
        if known {
            // Repaint the exact per-chat snapshot, including an authoritative
            // empty list, rather than merging another chat's visible state.
            self.on_config_update(options, true);
        }
    }

    /// Record a pick when a set_config_option reply carries no configOptions.
    /// Any option already known for this chat keeps its kind and choices; the
    /// provider/model fallback preserves compatibility with older servers.
    pub(crate) fn record_config_pick(&self, key: &str, config_id: &str, value: &str) {
        let option = {
            let state = self.inner.state.lock();
            let existing = state
                .session_configs
                .get(key)
                .and_then(|options| options.iter().find(|option| option.id == config_id))
                .cloned();
            match existing {
                Some(existing) => ConfigOption {
                    id: config_id.to_string(),
                    value: value.to_string(),
                    name: existing.name,
                    kind: existing.kind,
                    choices: existing.choices,
                },
                None if config_id == "provider" || config_id == "model" => ConfigOption {
                    id: config_id.to_string(),
                    value: value.to_string(),
                    name: String::new(),
                    kind: "unknown".to_string(),
                    choices: Vec::new(),
                },
                None => return,
            }
        };
        // This is a partial update for THIS chat. In particular, a delayed
        // reply for a background chat must not be merged into the visible
        // chat's picker snapshot.
        self.apply_config(key, vec![option], false);
    }

    /// Whether the last known option list identifies this id as boolean.
    /// Unknown/empty choice lists deliberately do not participate in this
    /// inference: only an explicit ACP kind can enable a boolean write.
    pub(crate) fn is_boolean_config(&self, key: &str, config_id: &str) -> bool {
        let state = self.inner.state.lock();
        state
            .session_configs
            .get(key)
            .and_then(|options| options.iter().find(|option| option.id == config_id))
            .is_some_and(|option| option.kind == "boolean")
    }

    /// The chat's known `(provider, model)`, if its config options ever
    /// reported them.
    pub(crate) fn session_model(&self, key: &str) -> Option<(Option<String>, Option<String>)> {
        self.inner
            .state
            .lock()
            .session_models
            .get(key)
            .cloned()
    }

    /// Publish a config snapshot for the currently displayed chat. Session
    /// state is updated separately by `apply_config`; this function only
    /// mirrors that chat's snapshot to the UI.
    fn on_config_update(&self, options: Vec<ConfigOption>, full: bool) {
        let snapshot = {
            let mut state = self.inner.state.lock();
            if full {
                state.config = options;
            } else {
                if options.is_empty() {
                    return;
                }
                merge_config_options(&mut state.config, options);
            }
            state.config.clone()
        };
        self.inner.listener.on_config(snapshot);
    }

    /// A successful session bind, announced to the UI. The shared exit for
    /// every main-wire path; a roam peer calls the listener at its own bind
    /// site (it has no `Core` handle, only the listener and shared hub).
    ///
    /// Call this AFTER the store has been painted and BEFORE Ready. Never call
    /// it for a rejected load or a bind-only load: those paths leave the chat
    /// unsettled and the client needs to keep waiting.
    fn on_session_opened(&self, session_id: String) {
        crate::session::emit_session_opened(self.inner.listener.as_ref(), &session_id);
    }

    /// A live-wire load/new succeeded. Bind-only is the live-turn exception:
    /// the wire adopted the session but deliberately did NOT replay it, so it
    /// is not an open the client can treat as settled.
    fn announce_live_bind(&self, display_id: &str, bind_only: bool, gen: Option<u64>) {
        if let Some(gen) = gen {
            if !self.live_completion_current(gen) {
                return;
            }
        }
        if !bind_only {
            self.on_session_opened(display_id.to_string());
        }
    }

    /// Invalidate the pending open watch when an intent binds on the live wire
    /// instead of through a handshake. Generation-bound so a concurrent new
    /// connection's watch survives.
    fn clear_open_watch_for(&self, gen: u64) {
        let mut state = self.inner.state.lock();
        if state
            .open_watch
            .as_ref()
            .map(|watch| watch.gen == gen)
            .unwrap_or(false)
        {
            state.open_watch = None;
        }
    }

    /// On Ready, turn the handshake's open watch into one success event — but
    /// only when the wire actually bound the session the UI asked for, and only
    /// when that session is the one on display. A failed load leaves `bound`
    /// empty and its watch cleared; a cold `ConnectSpec::Attach` has no watch.
    fn maybe_announce_open(&self, bound: Option<&str>, gen: Option<u64>) {
        let watch = {
            let mut state = self.inner.state.lock();
            let current = state.conn_gen;
            match state.open_watch.take() {
                Some(watch) if watch.gen == current && gen.is_none_or(|g| g == current) => {
                    Some(watch)
                }
                _ => None,
            }
        };
        let Some(watch) = watch else { return };
        let Some(bound) = bound else { return };
        let display = crate::session::display_id(None, bound);
        if watch
            .expected
            .is_some_and(|expected| expected.as_str() != display.as_str())
        {
            return;
        }
        if self.inner.hub.displayed_key().as_deref() != Some(display.as_str()) {
            return; // a hidden/bound session the UI never opened
        }
        self.on_session_opened(display);
    }

    /// An open/resume failed; nothing was substituted (see the listener's
    /// `on_session_open_failed`).
    pub fn on_session_open_failed(&self, session_id: String, message: String) {
        let gen = self.inner.state.lock().conn_gen;
        self.on_session_open_failed_for_gen(session_id, message, gen, None);
    }

    fn on_session_open_failed_for_gen(
        &self,
        session_id: String,
        message: String,
        gen: u64,
        open_token: Option<u64>,
    ) {
        {
            let _endpoint_guard = self.inner.endpoint_lock.lock();
            let mut state = self.inner.state.lock();
            if state.conn_gen != gen {
                return;
            }
            // Only the open that owned this forced refresh may abandon its
            // marker. A missing-cwd error or an old hook has no such ownership
            // proof and must leave the current claim untouched.
            let owned = open_token.is_some_and(|token| {
                state.opening.get(&session_id).is_some_and(|(candidate, owner)| {
                    *owner == gen && *candidate == token
                })
            });
            if owned
                && state.pending_cache_invalidation.get(&session_id).is_some_and(|claim| {
                    claim.open_token == open_token && claim.generation == gen
                })
            {
                state.pending_cache_invalidation.remove(&session_id);
            }
        }
        // A thread's conversation that the server no longer has is a DEAD LINK: drop it
        // here, in the one place a cached id is proven stale (grouse#19), so the next
        // refresh mints a fresh conversation instead of opening a dead one forever.
        // Forgetting it server-side is best effort — the client must hear about the
        // failure regardless.
        let dead: Option<String> = {
            let map = self.inner.thread_map.lock();
            map.iter()
                .find(|(_, id)| crate::session::display_id(None, id) == session_id)
                .map(|(label, _)| label.clone())
        };
        if let Some(label) = dead {
            self.inner.thread_map.lock().remove(&label);
            let label_owned = label.clone();
            let this = self.clone();
            crate::roam::runtime().spawn(async move {
                let _ = this
                    .tasks_call(move |wire| crate::tasks::link_params(wire, &label_owned, "", ""))
                    .await;
            });
        }
        self.inner
            .listener
            .on_session_open_failed(session_id, message);
    }

    fn mutate_session(&self, method: &str, params: Value) {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("");
        // Route session-bound mutations to the owning roam peer
        // (`roam:<label>:<id>` sessions live on the peer's connection, not the
        // main one). Before this, roam mutations went to the main connection,
        // which doesn't own the session — the remote never saw them, so the
        // change reverted on the next session/list (the app only showed it
        // optimistically).
        if session_id.starts_with("roam:") {
            let Some(peer) = self.peer_for_session(session_id) else {
                return;
            };
            let method = method.to_string();
            crate::roam::runtime().spawn_blocking(move || {
                if peer.rpc(&method, params).is_ok() {
                    // Re-list the peer's sessions so its drawer reflects the
                    // mutation (the peer owns its own list).
                    peer.relist();
                }
            });
            return;
        }
        let Some(conn) = self.inner.conn.lock().clone() else {
            return;
        };
        let core = self.clone();
        let method = method.to_string();
        crate::roam::runtime().spawn(async move {
            // Mutations carry no useful reply body; re-list so the sidebar
            // reflects them (desktop response() table).
            if conn.rpc_async(&method, params).await.is_ok() {
                core.list_sessions();
            }
        });
    }

    /// The connection that owns a display session id: a peer for a
    /// `roam:<label>:<id>` id, the main wire otherwise.
    fn owner_for(&self, display: &str) -> Option<Arc<dyn crate::session::ChatEndpoint>> {
        if display.starts_with(crate::session::ROAM_PREFIX) {
            return self
                .peer_for_session(display)
                .map(|peer| peer as Arc<dyn crate::session::ChatEndpoint>);
        }
        self.inner
            .conn
            .lock()
            .clone()
            .map(|conn| conn as Arc<dyn crate::session::ChatEndpoint>)
    }

    /// Resolve the roam peer owning a `roam:<label>:<id>` session, if any.
    fn peer_for_session(&self, session_id: &str) -> Option<Arc<crate::roam::RoamPeer>> {
        let peers = self.inner.peers.lock();
        crate::roam::peer_for_session(&peers, session_id)
    }

    // -- remote-change resync (CONTRACT §4) -----------------------------------

    /// `session_info_update` → `on_session_touched` + a debounced resync of
    /// the ACTIVE session (another client bumped it); other sessions just
    /// refresh the sidebar list.
    fn on_session_touched(&self, session_id: String, title: String, updated_at: String) {
        // The touch's `updatedAt` is NOT a freshness baseline: it is the write
        // time that every `session/load` moves (see `session::freshness_token`).
        // A real change is caught by the count instead — the relist below (a
        // background chat), the resync probe (the chat on screen), or the open's
        // own `session/info` verification.
        self.inner
            .listener
            .on_session_touched(session_id.clone(), title, updated_at.clone());
        if !updated_at.is_empty()
            && self
                .owner_for(&session_id)
                .is_some_and(|owner| !owner.supports_goose())
        {
            // Plain ACP has no session/info probe. Use the standard touch
            // timestamp only when no message-count token is already known;
            // a newer session/list count must not be overwritten by this
            // weaker fallback.
            let mut state = self.inner.state.lock();
            let has_count = state
                .session_freshness
                .get(&session_id)
                .is_some_and(|token| token.starts_with("messages:"));
            if !has_count {
                state
                    .session_freshness
                    .insert(session_id.clone(), updated_at);
            }
        }
        if self.active_session_id().as_deref() == Some(session_id.as_str()) {
            self.schedule_touch_debounce(session_id);
        } else {
            self.list_sessions();
        }
    }

    /// 1.5s debounce: a remote turn can bump a session repeatedly; each bump
    /// must not trigger a full resync (desktop m_touchDebounce).
    fn schedule_touch_debounce(&self, session_id: String) {
        let gen = {
            let mut state = self.inner.state.lock();
            state.touch_gen += 1;
            state.touch_gen
        };
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            core.on_touch_debounced(gen, session_id);
        });
    }

    fn on_touch_debounced(&self, gen: u64, session_id: String) {
        let mut state = self.inner.state.lock();
        if state.touch_gen != gen {
            return;
        }
        // THIS chat's own turn owns its transcript; other chats' turns are
        // irrelevant to whether a resync of this one is safe. Remember the
        // touch though: `finish_turn` must neither stamp this chat current nor
        // re-baseline its move test, and must re-arm the resync when the turn
        // releases the gate.
        if state.in_flight.contains(&session_id) {
            state.touched_during_turn.insert(session_id.clone());
            return;
        }
        if self.active_session_id().as_deref() != Some(session_id.as_str()) {
            return;
        }
        state.resync_ticks = 4; // initial probe + 3 follow-ups
        drop(state);
        self.probe_and_maybe_resync(session_id, gen);
    }

    fn probe_and_maybe_resync(&self, session_id: String, gen: u64) {
        let Some(owner) = self.owner_for(&session_id) else {
            return;
        };
        if !owner.supports_goose() {
            // Plain ACP has no session/info probe, but its standard touch
            // timestamp is still a change signal. Compare it with the exact
            // cache stamp and run the same debounced full-load resync; never
            // silently turn a remote write into a manual-refresh-only path.
            let listed = self
                .inner
                .state
                .lock()
                .session_freshness
                .get(&session_id)
                .cloned()
                .unwrap_or_default();
            let cached = self
                .cache_for_session(&session_id)
                .and_then(|cache| cache.load_transcript(&session_id));
            let empty = self.store_for(&session_id).is_empty();
            let stale = match cached {
                Some((_, stamp, _)) => listed != stamp,
                None => true,
            } || empty;
            if stale {
                self.note(format!(
                    "resync {session_id}: plain ACP touch moved the session timestamp"
                ));
                self.resync_current_session(&session_id);
            }
            return;
        }
        let params = json!({ "sessionId": owner.wire_id(&session_id) });
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            let reply =
                crate::session::request(owner.as_ref(), "_goose/unstable/session/info", params)
                    .await
                    .ok()
                    .and_then(|reply| reply.get("session").cloned());
            // The same reply carries the live run (goose 1.62). Seed it before the resync
            // decision so a chat whose turn is running elsewhere reads as busy here —
            // Stop/Steer available, sends steered rather than rejected (grouse#62).
            if let Some(session) = reply.as_ref() {
                let declared = crate::session::dispatch::declared_run_in_info(session);
                core.adopt_probed_run(&session_id, declared);
            }
            let probe = reply.map(|session| {
                let updated_at = session
                    .get("updatedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let message_count = session
                    .pointer("/_meta/messageCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                (updated_at, message_count)
            });
            core.on_session_probe(session_id, probe, gen);
        });
    }

    /// The probe moved (updatedAt/messageCount differ) → replay the session
    /// in place. Every probe consumes one tick, so the 8s follow-ups stop after
    /// `resync_ticks` even when a probe finds no move or fails — the old code
    /// only armed the next one in the `moved` branch, so a remote turn that had
    /// not landed by the first probe was never picked up.
    fn on_session_probe(&self, session_id: String, probe: Option<(String, i64)>, gen: u64) {
        let mut state = self.inner.state.lock();
        if state.touch_gen != gen {
            return; // a newer debounce owns this cycle; leave ITS ticks alone
        }
        if self.active_session_id().as_deref() != Some(session_id.as_str()) {
            state.resync_ticks = 0; // stale probe for a session we left
            return;
        }
        if state.resync_ticks <= 0 {
            return;
        }
        state.resync_ticks -= 1;
        let follow_up = state.resync_ticks > 0;
        let mut replay = None;
        if let Some((updated_at, message_count)) = probe {
            if !updated_at.is_empty() && message_count >= 0 {
                // The COUNT is the move test. `updatedAt` is the write time, and
                // every `session/load` moves it — this client's own background
                // history pages, or another device merely opening the chat — so
                // comparing it reloaded a conversation in which nothing had been
                // said (the same reason the cache stamp is a count, see
                // `session::freshness_token`).
                let moved = match state.sync_stamps.get(&session_id) {
                    Some((_, stamp_count)) => *stamp_count != message_count,
                    None => true,
                };
                if moved {
                    state
                        .sync_stamps
                        .insert(session_id.clone(), (updated_at, message_count));
                    replay = Some(session_id.clone());
                }
            }
        }
        drop(state);
        if let Some(key) = replay {
            self.resync_current_session(&key);
        }
        if follow_up {
            let core = self.clone();
            crate::roam::runtime().spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                core.probe_and_maybe_resync(session_id, gen);
            });
        }
    }

    /// Start one connection-scoped fallback poll. Goose does not broadcast a
    /// session write made on another ACP connection to every client, so a
    /// notification-only implementation can leave the second client stale.
    /// This is a bounded refresh loop tied to the wire generation, not a
    /// persistent scheduler or bootstrap daemon.
    fn start_sync_poll(&self) {
        let gen = self.inner.state.lock().conn_gen;
        {
            let mut state = self.inner.state.lock();
            if state.sync_poll_gen == gen {
                return;
            }
            state.sync_poll_gen = gen;
        }
        let weak = self
            .inner
            .self_ref
            .get()
            .cloned()
            .unwrap_or_else(std::sync::Weak::new);
        crate::roam::runtime().spawn(async move {
            loop {
                tokio::time::sleep(SYNC_POLL_INTERVAL).await;
                let Some(core) = weak.upgrade() else {
                    return;
                };
                if core.inner.state.lock().conn_gen != gen || !core.connected() {
                    return;
                }
                core.poll_active_session().await;
            }
        });
    }

    /// Re-read only the displayed main-wire session through standard ACP. The
    /// list remains authoritative; a moved token enters the normal resync path.
    async fn poll_active_session(&self) {
        let Some(key) = self.active_session_id() else {
            return;
        };
        if key.starts_with(crate::session::ROAM_PREFIX) || self.session_busy(&key) {
            return;
        }
        let Some(conn) = self.inner.conn.lock().clone() else {
            return;
        };
        let gen = conn.generation();
        if self.inner.state.lock().conn_gen != gen
            || !conn.is_ready()
            || !conn
                .server_capabilities()
                .is_some_and(|caps| caps.session_list)
        {
            return;
        }
        let before = self
            .inner
            .state
            .lock()
            .session_freshness
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let goose = conn.supports_goose();
        let Some(rows) = walk_session_list(&conn, &[], goose).await else {
            return;
        };
        if self.inner.state.lock().conn_gen != gen || conn.generation() != gen {
            return;
        }
        let parsed = crate::session::parse_sessions_for_endpoint(
            &json!({ "sessions": rows.clone() }),
            goose,
        );
        let token = parsed
            .0
            .iter()
            .find(|session| session.id == key)
            .map(|session| {
                crate::session::freshness_token_for_session(
                    session.message_count,
                    &session.updated_at,
                    goose,
                )
            })
            .unwrap_or_default();
        // Reuse the modes already learned by the full list walk; inventing a
        // session-id key here silently turns every dev chat back into chat on
        // the next freshness poll.
        let modes = {
            let state = self.inner.state.lock();
            modes_for_rows(&rows, &state.session_modes, goose)
        };
        let project_claims = if conn.project_tags()
            && conn
                .server_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tags())
        {
            let all_ids = crate::session::session_ids_from_values(&rows);
            crate::session::project_tag_claims(&*conn, &all_ids).await
        } else {
            crate::session::ProjectTagClaims::new()
        };
        if self.inner.state.lock().conn_gen != gen || conn.generation() != gen {
            return;
        }
        let project_tags = crate::session::project_claims_by_session(&project_claims);
        self.on_sessions_reply_for_gen(
            json!({ "sessions": rows, "modes": modes, "projectTags": project_tags }),
            gen,
            goose,
        );
        if self.inner.state.lock().conn_gen != gen {
            return;
        }
        if !before.is_empty() && !token.is_empty() && before != token && !self.session_busy(&key) {
            self.resync_current_session(&key);
        }
    }

    /// The server's copy of the chat on screen moved: catch up IN PLACE.
    ///
    /// A bounded MERGE, the same load a stale-cache open makes: the rows on
    /// screen stay, the recent tail is fetched, and the replay replaces them from
    /// the first row it re-supplies (`TranscriptStore::anchor_merge`). A tail that
    /// does not meet the held rows (a compaction renamed everything) keeps the
    /// tail and pages the rest in behind it (`session::replay_held`), so this
    /// covers a conversation that shrank as well as one that grew.
    ///
    /// This used to clear the chat and replay the WHOLE session (`tail: 0`). On a
    /// long conversation over a roam link that is a blank screen and then minutes
    /// of download, for what was usually one new message — reported 2026-12-09 as
    /// "it puts me back months and replays from there, slowly".
    fn resync_current_session(&self, session_id: &str) {
        let Some(owner) = self.owner_for(session_id) else {
            return;
        };
        let cwd = owner
            .session_cwd(session_id)
            .unwrap_or_else(|| self.resolve_cwd(session_id));
        if cwd.is_empty() && session_id.starts_with(crate::session::ROAM_PREFIX) {
            self.alert("cannot resync a Roam session without a known working directory");
            return;
        }
        let key = session_id.to_string();
        // The replay must be APPLIED. A previous live load can leave its
        // suppression armed (open a fresh cache → suppress), and without this
        // reset the merged tail would be dropped.
        owner.reset_replay_gates();
        self.emit_status(ConnectionStatus::Syncing);
        self.note(format!("resync {key}: the server moved — merging the recent tail"));
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            // The SAME lifecycle an open uses: the store's load slot (so a resync
            // can never append its rows beside an open's half-finished replay —
            // that interleaving is what put the first turn's tool runs at the
            // bottom of a reopened chat), a silent ingest, and ONE repaint.
            let store = core.store_for(&key);
            match crate::session::replay_session(
                owner.as_ref(),
                &core,
                &store,
                &key,
                &cwd,
                false,
                true,
            )
            .await
            {
                Ok(reply) => {
                    if let Some(options) = crate::session::parse_config_options_present(&reply) {
                        core.apply_config(&key, options, true);
                    }
                    // Finalize this exact session, not whichever session the
                    // main connection happens to have bound (a Roam resync can
                    // be for a peer chat). refresh_stamp persists the probed
                    // freshness on Goose; the immediate save covers plain ACP,
                    // where no session/info probe exists.
                    core.save_cache_for(&key);
                    core.refresh_stamp(&key, true);
                    core.emit_status(ConnectionStatus::Ready);
                    if let Some(peer) = core.peer_for_session(&key) {
                        peer.relist();
                    } else {
                        core.list_sessions();
                    }
                }
                Err(error) => {
                    core.emit_status(ConnectionStatus::Error {
                        message: format!("resync failed: {error}"),
                    });
                }
            }
        });
    }

    fn open_failed_hook(&self, gen: u64) -> Arc<dyn Fn(String, String) + Send + Sync> {
        let core = self.clone();
        Arc::new(move |session_id, message| {
            let open_token = {
                let state = core.inner.state.lock();
                if state.conn_gen != gen {
                    return;
                }
                state.opening.get(&session_id).and_then(|(token, owner)| {
                    (*owner == gen).then_some(*token)
                })
            };
            // No open succeeded on this wire: its Ready (which the spine still
            // emits for an advisory load failure) must not announce one. The
            // failure cleanup receives the open token captured from this wire.
            core.clear_open_watch_for(gen);
            core.on_session_open_failed_for_gen(session_id, message, gen, open_token);
        })
    }

    /// Apply the outbound image policy to a prompt's image blocks: every
    /// image over imgrescale::MAX_EDGE is downscaled once, here, so the wire
    /// payload, the echoed row and the transcript all carry the small one. A
    /// block that will not decode passes through unchanged (with an alert) —
    /// compression must never become "the message did not send".
    fn apply_image_policy(&self, mut prompt: Prompt) -> Prompt {
        if !self.inner.image_rescale.load(std::sync::atomic::Ordering::Relaxed) {
            return prompt;
        }
        let (_changed, passthrough) = crate::imgrescale::apply(&mut prompt);
        if passthrough > 0 {
            // Distinguishing "why is this image 4 MB" is worth one line: an
            // unreadable format rode the prompt unrescaled. A prompt where
            // every image was shrunk says nothing — that is the point.
            self.alert(format!(
                "sent {passthrough} image(s) in their original size (format not rescalable)"
            ));
        }
        prompt
    }

    /// An advisory failure on a control path: text to the UI, nothing else. It
    /// is deliberately NOT run through `emit_status` — the connection state is
    /// not `Alert`, and storing it there would park reconnect/ready logic on a
    /// variant nothing treats as a lifecycle state.
    fn alert(&self, message: impl AsRef<str>) {
        let message = message.as_ref().to_string();
        self.note(format!("alert: {message}"));
        self.inner
            .listener
            .on_status(ConnectionStatus::Alert { message });
    }


}

// ---------------------------------------------------------------------------
// File-cache safety helpers (the pure half of `fetch_file` / `upload_one`)
// ---------------------------------------------------------------------------

/// SHA-256 for the downloaded-bytes check, implemented here because the crate
/// has no direct `sha2` dependency and the coordinator owns `Cargo.toml`. A
/// hash mismatch must refuse to land a file, so it cannot depend on a crate
/// that only happens to be in the lockfile transitively.
mod file_digest {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    pub(super) fn hex(bytes: &[u8]) -> String {
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut padded = bytes.to_vec();
        padded.push(0x80);
        while padded.len() % 64 != 56 {
            padded.push(0);
        }
        padded.extend_from_slice(&((bytes.len() as u64).wrapping_mul(8)).to_be_bytes());

        for block in padded.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (slot, word) in w.iter_mut().take(16).enumerate() {
                let b = &block[slot * 4..slot * 4 + 4];
                *word = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            }
            for i in 16..64 {
                let x = w[i - 15];
                let y = w[i - 2];
                let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
                let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let (mut a, mut b, mut c, mut d) = (h[0], h[1], h[2], h[3]);
            let (mut e, mut f, mut g, mut hh) = (h[4], h[5], h[6], h[7]);
            for i in 0..64 {
                let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let t1 = hh
                    .wrapping_add(big_s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = big_s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
            h[5] = h[5].wrapping_add(f);
            h[6] = h[6].wrapping_add(g);
            h[7] = h[7].wrapping_add(hh);
        }
        let mut out = String::with_capacity(64);
        for word in h {
            use std::fmt::Write as _;
            let _ = write!(out, "{word:08x}");
        }
        out
    }
}

/// Only a canonical 64-character lowercase hex digest is trusted as a path
/// component. Byte-wise validation never slices a `str` on a UTF-8 boundary,
/// and rejects traversal, uppercase, NULs and every other non-hex byte.
fn canonical_digest(sha256: &str) -> Option<&str> {
    let bytes = sha256.as_bytes();
    (bytes.len() == 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then_some(sha256)
}

/// Pure path builder. A hostile digest falls back to the hashed display+path
/// key instead of ever becoming a path component; the file name is run through
/// `attachments::safe_file_name`, which rejects separators.
fn file_cache_path(
    root: &std::path::Path,
    display: &str,
    path: &str,
    name: &str,
    sha256: &str,
) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let key = match canonical_digest(sha256) {
        // Validation guarantees 64 ASCII bytes, so 16 bytes is a char boundary.
        Some(digest) => digest[..16].to_string(),
        None => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            display.hash(&mut hasher);
            path.hash(&mut hasher);
            format!("{:016x}", hasher.finish())
        }
    };
    root.join("files").join(format!(
        "{key}-{}",
        crate::attachments::safe_file_name(name)
    ))
}

/// Lexical containment: the file must be exactly one child of `<cache>/files`,
/// with no parent/root components or separators hiding in the leaf name.
fn path_within_files(root: &std::path::Path, candidate: &std::path::Path) -> bool {
    use std::path::Component;
    let files = root.join("files");
    if candidate.parent() != Some(files.as_path()) {
        return false;
    }
    let Some(leaf) = candidate.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains('/') || leaf.contains('\\') {
        return false;
    }
    !candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

/// Write all bytes and flush before the rename: a short write must never be
/// mistaken for a complete file just because the rename succeeded.
fn write_and_sync(file: &mut std::fs::File, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    file.write_all(data)?;
    file.sync_all()
}

/// A fresh, unguessable sibling name for the `.part` write. `create_new`
/// below keeps a hostile pre-existing symlink from being followed.
fn download_temp_path(final_path: &std::path::Path) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let leaf = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    final_path.with_file_name(format!(
        ".{leaf}.part-{}-{nanos}-{seq:08x}",
        std::process::id()
    ))
}

/// Assemble-and-land, entirely offline so hostile server fields can be tested
/// without a wire. A canonical digest is verified against the BYTES; on any
/// failure nothing is renamed into the cache.
fn land_download(
    root: &std::path::Path,
    display: &str,
    path: &str,
    name: &str,
    sha256: &str,
    data: &[u8],
) -> Result<PathBuf, String> {
    let local = file_cache_path(root, display, path, name, sha256);
    if !path_within_files(root, &local) {
        return Err("refusing a file path outside the cache".to_string());
    }
    let files = root.join("files");
    std::fs::create_dir_all(&files).map_err(|e| format!("cache dir: {e}"))?;
    // Canonical as well as lexical: a symlinked `files` directory must not
    // redirect the write outside the cache either.
    let real_files = std::fs::canonicalize(&files).map_err(|e| format!("cache dir: {e}"))?;
    let parent = local.parent().unwrap_or(files.as_path());
    let real_parent = std::fs::canonicalize(parent).map_err(|e| format!("cache dir: {e}"))?;
    if real_parent != real_files {
        return Err("refusing a file path outside the cache".to_string());
    }
    if let Ok(meta) = std::fs::symlink_metadata(&local) {
        if meta.file_type().is_symlink() {
            return Err("refusing to land over a symlink".to_string());
        }
    }
    if let Some(expected) = canonical_digest(sha256) {
        let actual = file_digest::hex(data);
        if actual != expected {
            return Err(format!(
                "digest mismatch: expected {expected}, downloaded {actual}"
            ));
        }
    }
    let temp = download_temp_path(&local);
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp).map_err(|e| format!("write: {e}"))?;
        if let Err(e) = write_and_sync(&mut file, data) {
            drop(file);
            let _ = std::fs::remove_file(&temp);
            return Err(format!("write: {e}"));
        }
    }
    if let Err(e) = std::fs::rename(&temp, &local) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("land: {e}"));
    }
    Ok(local)
}

/// Verify a copy already on disk before calling it a finished download: a
/// file named after a digest is only trustworthy if its bytes hash to it.
fn verify_cached_digest(path: &std::path::Path, sha256: &str) -> Result<(), String> {
    let Some(expected) = canonical_digest(sha256) else {
        return Ok(());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("read cached file: {e}"))?;
    let actual = file_digest::hex(&bytes);
    if actual != expected {
        return Err(format!(
            "cached file failed digest check: expected {expected}, found {actual}"
        ));
    }
    Ok(())
}

/// Write a secret (the roam identity) atomically, private from the FIRST byte:
/// a predictable temp name + chmod-after-rename leaves a window where the iroh
/// key is world-readable, and a planted symlink at the temp path would redirect
/// the write. `create_new` + a fresh name + `mode(0o600)` close both. The value
/// is never logged, on success or failure.
fn write_secret_file(path: &std::path::Path, value: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let leaf = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("secret");
    for attempt in 0..8 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = path.with_file_name(format!(
            ".{leaf}.tmp-{}-{nanos}-{seq:08x}-{attempt}",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = write_and_sync(&mut file, value.as_bytes()) {
            drop(file);
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
        drop(file);
        if let Err(e) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
        if let Some(parent) = path.parent() {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a private temporary file",
    ))
}

/// The display id an upload is routed by. The prompt's declared chat wins --
/// a queue drain may send to a chat other than the displayed one -- and the
/// display id is what `owner_for` needs to find a roam peer.
fn upload_target(expect: &Option<SendExpect>, active: Option<&str>) -> Option<String> {
    expect
        .as_ref()
        .map(|e| e.session_id.as_str())
        .filter(|id| !id.is_empty())
        .or(active)
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// Wire-format helpers
// ---------------------------------------------------------------------------

/// The prompt's own text, even when attachments ride along: the row still needs
/// its question. `None` when there is no text block at all — the caller must
/// still echo an attachment-only prompt, with an empty caption.
fn prompt_text(prompt: &Prompt) -> Option<String> {
    let mut text = String::new();
    for block in &prompt.blocks {
        if let PromptBlock::Text { text: t } = block {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(t);
        }
    }
    (!text.is_empty()).then_some(text)
}

/// How many non-text blocks (images, resources) the prompt carries.
fn prompt_attachments(prompt: &Prompt) -> u32 {
    prompt
        .blocks
        .iter()
        .filter(|b| !matches!(b, PromptBlock::Text { .. }))
        .count() as u32
}

/// The prompt's images as renderable data URIs (`data:<mime>;base64,<data>`).
/// The echoed row carries the pixels itself now, so the client sidelines its
/// own "match the pixels to the echoed row by text" queue entirely.
fn prompt_image_uris(prompt: &Prompt) -> Vec<String> {
    prompt
        .blocks
        .iter()
        .filter_map(
            |b| match b {
                PromptBlock::Image { mime_type, data } => {
                    Some(format!("data:{mime_type};base64,{data}"))
                }
                _ => None,
            },
        )
        .collect()
}

/// The JSON object a `tools/call` reply carries in its text block.
///
/// The attachments extension answers every tool with one `text` block holding
/// JSON, so this is the one place that unwrapping lives.
fn tool_json_payload(reply: &Value) -> Option<Value> {
    reply
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks
                .iter()
                .find_map(|block| block.get("text").and_then(Value::as_str))
        })
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
}

fn tool_json_field(reply: &Value, key: &str) -> Option<String> {
    tool_json_payload(reply)?
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Append one `resource_link` per uploaded file.
///
/// Links go AFTER the text: the question first, then what it is about, which is
/// how a person reads an email with attachments.
fn with_links(prompt: Prompt, uploaded: Vec<crate::attachments::UploadedFile>) -> Prompt {
    if uploaded.is_empty() {
        return prompt;
    }
    let mut prompt = prompt;
    for file in &uploaded {
        prompt.blocks.push(crate::attachments::link_block(file));
    }
    prompt
}

/// The core is the dispatch host for the main connection: display ids are the
/// wire ids, and the hub's display gate decides what paints.
impl Core {
    /// Seed turn state from a `session/info` probe (grouse#62).
    ///
    /// Probes START a run they find and NEVER END one. The reply is a snapshot: a null
    /// in it can predate the notification that reported the run we hold, and settling a
    /// live turn on stale information is the failure that leaves a chat stuck (or, worse,
    /// kills a turn the user is watching). So this only fills an unknown state.
    ///
    /// Seeding is what makes opening a chat that is mid-turn on ANOTHER device honest:
    /// Stop and Steer become available, and a send queues or steers instead of reaching a
    /// server that answers "session already has active run … use session/steer".
    fn adopt_probed_run(&self, key: &str, declared: Option<String>) {
        let Some(run) = declared else { return };
        if run.is_empty() {
            return; // explicitly idle: nothing to seed, and a probe never settles
        }
        let existing = self.inner.state.lock().active_runs.get(key).cloned();
        if let Some(existing) = existing {
            // A load can announce the run before the probe that would normally
            // start its follower. Repair that state instead of returning with
            // a permanently busy chat and no polling task.
            if existing == run {
                self.ensure_followed_run(key, &run);
            }
            return; // a different run is not overwritten by a stale snapshot
        }
        self.note(format!("run-adopt {key} run={run} (session/info)"));
        // The notification path, reused whole: it records the run, marks the chat
        // in-flight (so sends queue), and emits `on_active_run` to the clients.
        crate::session::DispatchHost::active_run(self, key.to_string(), run.clone());
        // Nothing will tell this client when that run ends (goose streams a turn
        // to the connection that started it), so ask until it does. The helper
        // is idempotent and excludes a prompt sent by this client.
        self.ensure_followed_run(key, &run);
    }
}

impl crate::session::DispatchHost for Core {
    fn display_id(&self, wire: &str) -> String {
        crate::session::display_id(None, wire)
    }
    fn supports_goose(&self, key: &str) -> bool {
        self.owner_for(key)
            .is_some_and(|owner| owner.supports_goose())
    }
    fn store(&self, key: &str) -> Arc<TranscriptStore> {
        // The DISPATCH funnel, not the store accessor: while a backfill page is
        // in flight this key's rows belong to a scratch store, so the page
        // cannot touch the transcript on screen (see `Core::page`).
        self.inner.hub.dispatch_store(key)
    }
    fn touched(&self, key: String, title: String, updated_at: String) {
        self.on_session_touched(key, title, updated_at);
    }
    fn active_run(&self, key: String, run_id: String) {
        if run_id.is_empty() {
            self.note(format!("run-end notification {key}"));
            // goose emits this BEFORE it answers `session/prompt`, so it is the
            // earliest authoritative "this run is over" a client ever sees —
            // and the only one that still arrives when the response is lost.
            // The run-end is claimed once (`active_runs` held a live id), so a
            // bare title update cannot end anything.
            let ended = self.inner.state.lock().active_runs.remove(&key);
            if let Some(ended) = ended {
                // Remember WHICH run ended: a later `session_info_update` that
                // repeats this id must not re-arm a dead turn (see `ended_runs`).
                self.inner
                    .state
                    .lock()
                    .ended_runs
                    .insert(key.clone(), ended);
                self.inner.listener.on_active_run(key.clone(), String::new());
                self.finish_turn(&key, "ended", true);
            }
        } else {
            {
                let mut state = self.inner.state.lock();
                if state.ended_runs.get(&key) == Some(&run_id) {
                    // A run that already ended, repeated by a touch. Re-arming it
                    // would leave the chat busy forever: the client sets busy on
                    // the id, and the end for that run has already been sent.
                    drop(state);
                    self.note(format!("run-start {key} run={run_id} IGNORED (ended)"));
                    return;
                }
                state.active_runs.insert(key.clone(), run_id.clone());
                // A run id is a turn in flight, whoever started it. Without this
                // the CORE would not know the turn exists, and the end-of-turn
                // signal — `activeRunId: null`, or the prompt's response — would
                // find nothing to release: `finish_turn` returns early and emits
                // no `run_ended`, so the app that adopted the run (it marks the
                // chat busy the moment it sees an id) stays "working" until its
                // user presses Stop. Measured on a roam chat after a link drop:
                // the turn was released by `turn_lost`, goose re-announced the
                // still-running run on reconnect, and the reply landed with the
                // chat stuck on `Queue message…`.
                state.in_flight.insert(key.clone());
                state.incomplete.insert(key.clone());
            }
            self.note(format!("run-start {key} run={run_id}"));
            // A run announced without a local `turn_mark` belongs to another
            // ACP connection. Start the same follower used by a probe; local
            // prompts keep their native stream and are not polled.
            self.ensure_followed_run(&key, &run_id);
            self.inner.listener.on_active_run(key, run_id);
        }
    }
    fn turn_lost(&self, key: &str) {
        self.note(format!("turn-lost {key}"));
        // The wire that owned this turn is gone: nothing can end it any more,
        // so end it here. `finish_turn` is a no-op when no turn was live, which
        // is the common case (an idle link dropping).
        self.finish_turn(key, "error", false);
    }
    fn config(&self, key: &str, options: Vec<ConfigOption>, full: bool) {
        self.apply_config(key, options, full);
    }
    fn usage(&self, key: &str, used: i64, size: i64, cost: f64, currency: String) {
        if self.inner.hub.is_displayed(key) {
            self.inner.listener.on_usage(used, size, cost, currency);
        }
    }
    fn commands(&self, _key: &str, commands: Vec<SlashCommand>) {
        // Slash commands are a connection-level capability, not chat content:
        // forward them even while a transient session is binding (the old
        // spine behavior). Grouse-local commands (`/advisor`) ride along.
        let features = self.features();
        let merged = {
            let mut state = self.inner.state.lock();
            state.server_commands = commands;
            merged_commands(&state, features)
        };
        self.inner.listener.on_commands(merged);
    }
    fn permission(&self, key: &str, mut request: PermissionRequest) {
        // The approval record must name its chat and wire: the reader may be
        // looking at a different chat when a roam peer's tool asks, and the
        // answer still routes by tool_call_id. The wire fills these where it
        // knows them; the display id is enough to backfill either one.
        if request.session_id.is_empty() {
            request.session_id = key.to_string();
        }
        if request.owner.is_empty() {
            let owner = self.session_owner(key.to_string());
            request.owner = if owner.kind == "roam" {
                owner.label
            } else {
                "main".to_string()
            };
        }
        // A side-channel session (the advisor, the run-labeller) has nobody watching it: a
        // parked request would wait for an answer no human can give, and `session/prompt` has
        // no timeout — the review would hang for the life of the process rather than say less.
        // Refuse it, and record that we did: verification is a convenience, not a licence.
        if self.inner.state.lock().summarizer_ids.contains(key) {
            let id = request.tool_call_id.clone();
            self.note(format!(
                "side channel {key}: permission refused ({})",
                request.title
            ));
            // The same routing the UI's answer takes: by tool_call_id, whichever wire owns it.
            if let Err(error) = crate::spine::respond_permission(
                &id,
                PermissionOutcome::Cancelled,
                Some(self as *const Core as usize),
            ) {
                self.note(format!("side channel {key}: could not refuse — {error}"));
            }
            return;
        }
        self.inner.listener.on_permission_request(request);
    }
    fn quiet_replay(&self, key: &str) {
        self.inner.state.lock().quiet_replays.insert(key.to_string());
    }
    fn begin_replay(&self, key: &str, suppress: bool) {
        let (total, quiet) = {
            let mut state = self.inner.state.lock();
            state.replaying.insert(key.to_string());
            state.replay_seen.remove(key);
            if suppress {
                state.suppressing.insert(key.to_string());
            } else {
                state.suppressing.remove(key);
            }
            (
                state.message_counts.get(key).copied().unwrap_or(0),
                state.quiet_replays.contains(key),
            )
        };
        // A SUPPRESSED load replays its rows only to throw them away: the cache it was
        // planned from is already current. There is no progress to report, and emitting
        // "0 of N" made every cached open flash the client's loading bar for a replay
        // that never painted a row — the bar that appeared even though the transcript
        // was already on screen.
        // A QUIET one (a merge) runs behind the cache paint: same rule.
        if !suppress && !quiet {
            self.inner
                .listener
                .on_replay_progress(key.to_string(), 0, total, false);
        }
    }
    fn begin_open(&self, key: &str) -> Option<u64> {
        self.claim_open(key)
    }
    fn end_open(&self, key: &str, token: u64) {
        self.release_open(key, token);
    }
    fn hold_replay_admission(&self, key: &str) {
        let mut state = self.inner.state.lock();
        state.suppressing.insert(key.to_string());
        state.replay_admission_hold.insert(key.to_string());
    }
    fn release_replay_admission(&self, key: &str) {
        self.inner
            .state
            .lock()
            .replay_admission_hold
            .remove(key);
    }
    fn end_replay(&self, key: &str) {
        let (loaded, total, suppressed) = {
            let mut state = self.inner.state.lock();
            state.replaying.remove(key);
            // The open guard, not this shared replay-completion hook, releases
            // the opening token. That keeps an older connection from clearing a
            // newer open's claim.
            let suppressed = state.suppressing.remove(key) | state.quiet_replays.remove(key);
            let loaded = state
                .replay_seen
                .remove(key)
                .map(|seen| seen.len() as i64)
                .unwrap_or(0);
            (loaded, state.message_counts.get(key).copied().unwrap_or(0), suppressed)
        };
        if !suppressed {
            self.inner
                .listener
                .on_replay_progress(key.to_string(), loaded, total, true);
        }
    }
    fn restart_replay(&self, key: &str, suppress: bool) {
        let mut state = self.inner.state.lock();
        state.replay_seen.remove(key);
        state.quiet_replays.remove(key);
        if suppress {
            state.suppressing.insert(key.to_string());
        } else {
            state.suppressing.remove(key);
        }
    }
    fn replay_cleanup(&self, _key: &str) {
        self.flush_pending();
    }
    fn replay_tick(&self, key: &str, message_id: &str) {
        let (loaded, total, emit) = {
            let mut state = self.inner.state.lock();
            // Record rows even for suppressed/quiet replays. They are needed
            // to distinguish a genuinely empty authoritative reply from a
            // merge that merely has no progress UI.
            let replaying = state.replaying.contains(key)
                || state.backfill.get(key).is_some_and(|b| b.page.is_some());
            if !replaying {
                return;
            }
            let suppressing = state.suppressing.contains(key);
            let quiet = state.quiet_replays.contains(key);
            let total = state.message_counts.get(key).copied().unwrap_or(0);
            let seen = state.replay_seen.entry(key.to_string()).or_default();
            let before = seen.len();
            seen.insert(message_id.to_string());
            if suppressing || quiet {
                return;
            }
            let loaded = seen.len();
            // A reassurance, not an odometer: redraw every 25 messages, or every
            // one while the session is small enough that 25 would be a jump.
            let emit =
                loaded != before && (loaded.is_multiple_of(25) || total <= 25 || loaded as i64 == total);
            (loaded as i64, total, emit)
        };
        if emit {
            self.inner
                .listener
                .on_replay_progress(key.to_string(), loaded, total, false);
        }
    }
    fn replay_row_count(&self, key: &str) -> Option<usize> {
        Some(
            self.inner
                .state
                .lock()
                .replay_seen
                .get(key)
                .map_or(0, HashSet::len),
        )
    }
    fn mark_incomplete(&self, key: &str) {
        self.inner.state.lock().incomplete.insert(key.to_string());
    }
    fn replaying(&self, key: &str) -> bool {
        let state = self.inner.state.lock();
        // A page is a replay too: its thought chunks are framing for the calls
        // that follow them, never rows of their own.
        state.replaying.contains(key) || state.backfill.get(key).is_some_and(|b| b.page.is_some())
    }
    fn paging(&self, key: &str) -> bool {
        self.inner
            .state
            .lock()
            .backfill
            .get(key)
            .is_some_and(|b| b.page.is_some())
    }
    fn replay_backlog(&self, key: &str, skipped: usize, tail: usize) {
        self.note_backlog(key, skipped, tail);
    }
    /// May a chunk for `key` land in its store right now?
    ///
    /// Only while a load planned from a CURRENT cache is replaying that one
    /// session (the store is held and painted once at the end, so the tail the
    /// server sends is by definition already on screen). The window is per
    /// session, so it can never drop another chat's chunks — a chat on a peer
    /// went silent when the main connection happened to be in that window.
    fn accepts_chat(&self, key: &str) -> bool {
        let state = self.inner.state.lock();
        !state.suppressing.contains(key) && !state.replay_admission_hold.contains(key)
    }
    fn accepts_chat_message(
        &self,
        key: &str,
        _message_id: Option<&str>,
        live_content: bool,
    ) -> bool {
        if !self.accepts_chat(key) {
            return false;
        }
        let mut state = self.inner.state.lock();
        let owned_by_replay = state.replaying.contains(key)
            || state.backfill.get(key).is_some_and(|b| b.page.is_some());
        // A live transcript/tool row outside replay means the remote run is
        // streaming here after all. Metadata must not do this: it is also how
        // a load or a probe reports the run, and clearing the follower there
        // leaves the phone busy with no rows and no end notification.
        if live_content && !owned_by_replay {
            state.unstreamed_runs.remove(key);
        }
        if owned_by_replay {
            // Only a turn streamed on THIS wire is live traffic beside a load.
            // A run followed from another connection must still accept the
            // server's replay rows. Do not use replay_seen here: dispatch has
            // not accounted for this chunk yet, and a new replay id is valid.
            return !(state.in_flight.contains(key) && !state.unstreamed_runs.contains_key(key));
        }
        true
    }
    fn background(&self, key: &str) {
        self.inner.hub.mark_new(key);
    }
    fn endpoint_ready(&self, _label: Option<&str>) {
        self.flush_pending();
        self.retry_pending_advisor_reviews();
    }
    fn owner_id(&self) -> usize {
        self as *const crate::Core as usize
    }
    fn working_dir_updated(&self, session_id: &str, cwd: &str) {
        self.on_working_dir_updated(session_id, cwd);
    }
    fn cache_session(&self, key: &str) {
        self.save_cache_for(key);
    }
    fn cache_invalidation(&self, key: &str, success: bool) {
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        if success && self.endpoint_transition_blocks(key) {
            return;
        }
        let invalidate = self
            .inner
            .state
            .lock()
            .pending_cache_invalidation
            .remove(key)
            .is_some();
        if success && invalidate {
            if let Some(cache) = self.cache_for_session(key) {
                cache.forget(key);
            }
        }
    }
    fn cache_invalidation_claim(&self, key: &str, success: bool, claim: CacheInvalidationClaim) {
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        if success && self.endpoint_transition_blocks(key) {
            return;
        }
        let invalidate = {
            let mut state = self.inner.state.lock();
            if state.pending_cache_invalidation.get(key) == Some(&claim) {
                state.pending_cache_invalidation.remove(key).is_some()
            } else {
                false
            }
        };
        if !success || !invalidate {
            return;
        }
        if key.starts_with(crate::session::ROAM_PREFIX) {
            // Keep the peer registry locked through the delete: replacing a
            // peer with the same label must not turn this into deletion of the
            // new machine's cache. The endpoint fingerprint is checked too.
            let peers = self.inner.peers.lock();
            let Some(peer) = peers.iter().find(|peer| {
                let prefix = format!("roam:{}:", peer.label());
                key.starts_with(&prefix)
            }) else {
                return;
            };
            let cache = peer.cache_store();
            if cache.endpoint().as_deref() == claim.endpoint.as_deref() {
                cache.forget(key);
            }
            return;
        }
        let cache = self.inner.cache.clone();
        // The main CacheStore is shared and its endpoint is mutable. The
        // endpoint lock makes this check + delete atomic with connect_with.
        if cache.endpoint().as_deref() == claim.endpoint.as_deref() {
            cache.forget(key);
        }
    }
    fn arm_cache_invalidation(&self, key: &str) -> CacheInvalidationClaim {
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        if self.endpoint_transition_blocks(key) {
            return CacheInvalidationClaim::default();
        }
        let endpoint = if key.starts_with(crate::session::ROAM_PREFIX) {
            self.peer_for_session(key)
                .and_then(|peer| peer.cache_store().endpoint())
        } else {
            self.inner.cache.endpoint()
        };
        let mut state = self.inner.state.lock();
        // A forced refresh without an owning open is not allowed to create an
        // unowned invalidation that a later, unrelated replay could consume.
        let Some((open_token, generation)) = state.opening.get(key).copied() else {
            return CacheInvalidationClaim::default();
        };
        state.next_pending_id += 1;
        let claim = CacheInvalidationClaim {
            token: state.next_pending_id,
            open_token: Some(open_token),
            generation,
            endpoint,
        };
        state
            .pending_cache_invalidation
            .insert(key.to_string(), claim.clone());
        claim
    }
    fn note(&self, line: String) {
        // Disambiguate: `Core::note` is the inherent turn-log writer. A bare
        // `self.note(line)` here would recurse into THIS method.
        Core::note(self, line);
    }
    fn is_incomplete(&self, key: &str) -> bool {
        self.inner.state.lock().incomplete.contains(key)
    }
    fn turn_in_flight(&self, key: &str) -> bool {
        // The trait's meaning is "the store is newer than the server", which a
        // turn streamed elsewhere is not.
        self.turn_streams_here(key)
    }
    fn clear_incomplete(&self, key: &str) {
        self.inner.state.lock().incomplete.remove(key);
    }
    fn freshness(&self, key: &str) -> String {
        self.inner
            .state
            .lock()
            .session_freshness
            .get(key)
            .cloned()
            .unwrap_or_default()
    }
    fn session_config(&self, key: &str) -> Vec<ConfigOption> {
        self.inner
            .state
            .lock()
            .session_configs
            .get(key)
            .cloned()
            .unwrap_or_default()
    }
    fn session_mode(&self, key: &str, mode: &str) {
        if mode.is_empty() {
            return;
        }
        self.inner
            .state
            .lock()
            .session_modes
            .insert(key.to_string(), mode.to_string());
    }

    fn record_freshness(&self, key: &str, token: &str) {
        if !token.is_empty() {
            self.inner
                .state
                .lock()
                .session_freshness
                .insert(key.to_string(), token.to_string());
        }
    }
    fn tool_run(&self, key: &str, run_id: &str) {
        {
            let mut state = self.inner.state.lock();
            let runs = state.turn_runs.entry(key.to_string()).or_default();
            if !runs.iter().any(|id| id == run_id) {
                runs.push(run_id.to_string());
            }
        }
        // A call landed in this phase: give it a name while it is still open.
        // The pass is debounced and budgeted, so a 15-call loop is a few model
        // requests, not fifteen.
        self.schedule_open_label(key, run_id);
    }
    fn step_closed(&self, key: &str) {
        self.schedule_step_labels(key);
    }
    fn stamp_probe(&self, key: &str, persist: bool) {
        self.refresh_stamp(key, persist);
    }
    fn is_summarizer(&self, key: &str) -> bool {
        self.inner.state.lock().summarizer_ids.contains(key)
    }
    fn summarizer_chunk(&self, key: &str, text: &str) -> bool {
        let mut state = self.inner.state.lock();
        if !state.summarizer_ids.contains(key) {
            return false;
        }
        state
            .summarizer_replies
            .entry(key.to_string())
            .or_default()
            .push_str(text);
        true
    }
    fn take_summarizer_reply(&self, key: &str) -> String {
        // Keep the id registered until the truncate reply: late updates from
        // that session must not create a store.
        self.inner
            .state
            .lock()
            .summarizer_replies
            .remove(key)
            .unwrap_or_default()
    }
}

/// Whether a call is DELIBERATE background work: the only background work goose
/// exposes over ACP is a spawn (a `delegate`), which runs its own session and reports
/// through the parent's row.
///
/// A shell command, a read, an edit — every step of the turn itself — is NOT background
/// work, even while it runs. The panel used to list any in-flight call, so a chat where
/// the model was working through a dozen `shell` calls read as a stack of "background
/// commands", which is not what those are (reported 2026-11-12). The live chip in the
/// transcript already says a call is running; this panel is for work that is not the
/// conversation's own next step.
pub(crate) fn is_background_work(tool_name: Option<&str>) -> bool {
    // goose's tool ids are `extension__tool` for an extension tool and bare for a
    // platform one, so compare the last segment. `delegate` is summon's spawn.
    let Some(name) = tool_name.filter(|name| !name.is_empty()) else {
        return false;
    };
    matches!(name.rsplit("__").next(), Some("delegate"))
}

/// A lane's TITLE: what the agent is doing, not the name of the tool doing it.
///
/// The panel used to print the raw call title, so a delegate lane read `delegate`
/// above a clipped JSON arguments blob — the tool's name instead of its work
/// (gh #46). The run's own summary is the phase label the transcript chip already
/// shows, so prefer it; with none (a cache paint, a replay without the model's
/// narration) fall back to the same [`crate::transcript::tool_label`] the chip
/// falls back to, which says "Delegating audit the sleep race". The bare title
/// survives only when that has nothing either, and the client's blank guard is
/// the last resort.
fn lane_title(summary: &str, title: &str, detail: &str) -> String {
    let summary = summary.trim();
    if !summary.is_empty() {
        return summary.to_string();
    }
    let labelled = crate::transcript::tool_label(title, detail);
    if labelled.trim().is_empty() {
        title.trim().to_string()
    } else {
        labelled
    }
}

/// One transcript tool call as a work lane, or `None` when it is not background work
/// (see [`is_background_work`]): a step of this turn, however long it runs, is the
/// transcript's business, not the panel's.
/// `running` is the caller's judgement, not `status == "in_progress"`: it also needs the
/// chat to hold a turn AND the call to belong to it (see `Core::activity`). An open call
/// that fails those tests is a response that never came, and is history.
fn work_lane(
    id: &str,
    title: &str,
    detail: &str,
    status: &str,
    steps: &[SubagentStep],
    running: bool,
    background: bool,
) -> Option<ActiveWork> {
    // A child step is proof a sub-agent ran, whatever the tool was called; the tool
    // NAME covers the window before its first child call, when the only evidence is
    // that this row IS a spawn.
    if !background && steps.is_empty() {
        return None;
    }
    Some(ActiveWork {
        id: id.to_string(),
        title: title.trim().to_string(),
        detail: one_line(detail),
        status: status.to_string(),
        running,
        outcome: outcome_of(status, running),
        subagent: !steps.is_empty(),
        steps: steps.to_vec(),
    })
}

/// A lane's outcome, as a client prints it.
///
/// `status` is the TOOL CALL's lifecycle, and for a delegate that is only ever "completed":
/// the call returns its ack ("Delegated to subagent X") a second after it is issued, while
/// the subagent runs on inside the same turn. So the call's status can say "failed", but it
/// cannot say "running" — that comes from the turn (see [`Core::activity`]) — and a stopped
/// turn rewrites the row to "cancelled", which the store can do and this getter cannot.
fn outcome_of(status: &str, running: bool) -> String {
    if running {
        return "running".to_string();
    }
    match status {
        "cancelled" => "cancelled".to_string(),
        "failed" => "failed".to_string(),
        "in_progress" => "unfinished".to_string(),
        _ => "completed".to_string(),
    }
}

/// A brief one line: tool arguments are JSON documents and a panel row is one line.
fn one_line(text: &str) -> String {
    const CAP: usize = 200;
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > CAP {
        let mut cut: String = flat.chars().take(CAP).collect();
        cut.push('…');
        cut
    } else {
        flat
    }
}

/// The cache + identity directory (CONTRACT §7.4 says the UI supplies a
/// CacheDir at construction, but the skeleton constructor does not carry one;
/// the core defaults to the platform data dir).
fn default_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir).join("grouse");
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/share/grouse"))
        .unwrap_or_else(|| PathBuf::from(".").join("grouse-cache"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// Records only the events these tests assert on.
    struct Events(StdMutex<Vec<String>>);

    impl Events {
        fn lines(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
        fn run_ends(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter(|line| line.starts_with("run_ended "))
                .collect()
        }
        fn opened(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("opened ").map(str::to_string))
                .collect()
        }
        fn tasks(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("tasks ").map(|s| s.to_string()))
                .collect()
        }
        fn alerts(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("alert ").map(str::to_string))
                .collect()
        }
        fn hidden_work(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("hidden_work ").map(str::to_string))
                .collect()
        }
        fn permissions(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("permission ").map(str::to_string))
                .collect()
        }
        fn command_lists(&self) -> Vec<String> {
            self.lines()
                .into_iter()
                .filter_map(|line| line.strip_prefix("commands ").map(str::to_string))
                .collect()
        }
        fn push(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }
    }

    impl CoreListener for Events {
        fn on_session_deleted(&self, _: String) {}
        fn on_advisor_report(&self, session_id: String, notes: Vec<AdvisorNote>) {
            for note in notes {
                self.push(format!("advisor {session_id} {} {}", note.severity, note.text));
            }
        }
        fn on_hidden_work(&self, kind: String, count: i32) {
            self.push(format!("hidden_work {kind} {count}"));
        }

    fn on_sensitivity(&self, _data: String) {}
    fn on_thread_timeline(&self, _label: String, _rows: Vec<crate::TimelineRow>) {}
        fn on_replay_progress(&self, _: String, _: i64, _: i64, _: bool) {}
    fn on_file(&self, _: crate::attachments::FileEvent) {}
        fn on_status(&self, status: ConnectionStatus) {
            if let ConnectionStatus::Alert { message } = status {
                self.push(format!("alert {message}"));
            }
        }
        fn on_sessions(&self, _: Vec<SessionSummary>) {}
        fn on_item(&self, _: TranscriptOp) {}
        fn on_usage(&self, _: i64, _: i64, _: f64, _: String) {}
        fn on_run_ended(&self, session: String, stop: String) {
            self.push(format!("run_ended {session} {stop}"));
        }
        fn on_speak(&self, _: String) {}
        fn on_config(&self, _: Vec<ConfigOption>) {}
        fn on_permission_request(&self, request: PermissionRequest) {
            self.push(format!(
                "permission {} {} {}",
                request.tool_call_id, request.session_id, request.owner
            ));
        }
        fn on_elicitation_request(&self, _request: ElicitationRequest) {}
        fn on_session_touched(&self, _: String, _: String, _: String) {}
        fn on_projects(&self, _: Vec<ProjectSummary>) {}
        fn on_roam_peer_status(&self, _: String, _: String) {}
        fn on_roam_sessions(&self, _: String, _: Vec<SessionSummary>) {}
        fn on_peer_new_session(&self, _: String, _: String) {}
        fn on_active_run(&self, session: String, run: String) {
            self.push(format!("active_run {session} {run}"));
        }
        fn on_commands(&self, commands: Vec<SlashCommand>) {
            let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
            self.push(format!("commands {}", names.join(",")));
        }
        fn on_session_open_failed(&self, _: String, _: String) {}
        fn on_session_opened(&self, session_id: String) {
            self.push(format!("opened {session_id}"));
        }
        fn on_tasks(&self, tasks: String) {
            self.push(format!("tasks {tasks}"));
        }
        fn on_thread_ready(&self, label: String, session: String) {
            self.push(format!("thread_ready {label} {session}"));
        }
    }

    fn core() -> (Arc<Core>, Arc<Events>) {
        let dir = std::env::temp_dir().join(format!(
            "grouse-core-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        core_in(&dir)
    }

    /// A core whose cache directory the test knows, so it can seed a file on disk.
    fn core_in(dir: &std::path::Path) -> (Arc<Core>, Arc<Events>) {
        let events = Arc::new(Events(StdMutex::new(Vec::new())));
        let listener: Arc<dyn CoreListener> = events.clone();
        let core = Core::new(Box::new(ArcListener(listener)), dir.to_string_lossy().to_string());
        (core, events)
    }

    /// `Core::new` takes `Box<dyn CoreListener>`; this lets a test keep its own
    /// handle on the same recorder.
    struct ArcListener(Arc<dyn CoreListener>);

    impl CoreListener for ArcListener {
        fn on_session_deleted(&self, session_id: String) {
            self.0.on_session_deleted(session_id);
        }
        fn on_advisor_report(&self, session_id: String, notes: Vec<AdvisorNote>) {
            self.0.on_advisor_report(session_id, notes);
        }
        fn on_hidden_work(&self, kind: String, count: i32) {
            self.0.on_hidden_work(kind, count);
        }

    fn on_sensitivity(&self, _data: String) {}
    fn on_thread_timeline(&self, _label: String, _rows: Vec<crate::TimelineRow>) {}
        fn on_file(&self, event: crate::attachments::FileEvent) {
            self.0.on_file(event);
        }
        fn on_replay_progress(&self, s: String, l: i64, t: i64, d: bool) {
            self.0.on_replay_progress(s, l, t, d);
        }
        fn on_status(&self, status: ConnectionStatus) {
            self.0.on_status(status);
        }
        fn on_sessions(&self, sessions: Vec<SessionSummary>) {
            self.0.on_sessions(sessions);
        }
        fn on_item(&self, op: TranscriptOp) {
            self.0.on_item(op);
        }
        fn on_usage(&self, used: i64, size: i64, cost: f64, currency: String) {
            self.0.on_usage(used, size, cost, currency);
        }
        fn on_run_ended(&self, session_id: String, stop_reason: String) {
            self.0.on_run_ended(session_id, stop_reason);
        }
        fn on_speak(&self, text: String) {
            self.0.on_speak(text);
        }
        fn on_config(&self, options: Vec<ConfigOption>) {
            self.0.on_config(options);
        }
        fn on_permission_request(&self, request: PermissionRequest) {
            self.0.on_permission_request(request);
        }
        fn on_elicitation_request(&self, request: ElicitationRequest) {
            self.0.on_elicitation_request(request);
        }
        fn on_session_touched(&self, session_id: String, title: String, updated_at: String) {
            self.0.on_session_touched(session_id, title, updated_at);
        }
        fn on_projects(&self, projects: Vec<ProjectSummary>) {
            self.0.on_projects(projects);
        }
        fn on_roam_peer_status(&self, label: String, status: String) {
            self.0.on_roam_peer_status(label, status);
        }
        fn on_roam_sessions(&self, label: String, sessions: Vec<SessionSummary>) {
            self.0.on_roam_sessions(label, sessions);
        }
        fn on_peer_new_session(&self, label: String, session_id: String) {
            self.0.on_peer_new_session(label, session_id);
        }
        fn on_active_run(&self, session_id: String, run_id: String) {
            self.0.on_active_run(session_id, run_id);
        }
        fn on_commands(&self, commands: Vec<SlashCommand>) {
            self.0.on_commands(commands);
        }
        fn on_session_open_failed(&self, session_id: String, message: String) {
            self.0.on_session_open_failed(session_id, message);
        }
        fn on_session_opened(&self, session_id: String) {
            self.0.on_session_opened(session_id);
        }
        fn on_thread_ready(&self, label: String, session_id: String) {
            self.0.on_thread_ready(label, session_id);
        }
        fn on_tasks(&self, tasks: String) {
            self.0.on_tasks(tasks);
        }
    }

    #[test]
    fn the_run_end_notification_ends_the_turn_exactly_once() {
        // goose declares the run over BEFORE it answers `session/prompt`, and on
        // roam the response was measured failing to arrive at all while the rest
        // of the stream stayed healthy. Ending the turn on the notification is
        // what keeps that from leaving the app "thinking" until its user hits
        // Stop; the late response must then be a no-op (not a second end, and not
        // an end imposed on a newer turn).
        let (core, events) = core();
        let key = "roam:Phaethon:s1".to_string();
        core.inner.hub.display(&key);
        core.inner.state.lock().in_flight.insert(key.clone());

        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-9".to_string());
        crate::session::DispatchHost::active_run(&*core, key.clone(), String::new());

        assert_eq!(events.run_ends(), vec![format!("run_ended {key} ended")]);
        assert!(!core.turn_in_flight(key.clone()));
        assert!(
            !core.finish_turn(&key, "end_turn", true),
            "the response cannot end a turn the notification already closed"
        );
        assert_eq!(events.run_ends().len(), 1);

        // A later bare title update must clear nothing: no run was live.
        crate::session::DispatchHost::active_run(&*core, key.clone(), String::new());
        assert_eq!(events.run_ends().len(), 1);
    }

    /// A reader who speaks after a review began supersedes it: the notes describe a
    /// turn they have left, so they are dropped rather than answered.
    ///
    /// Measured 2026-12-11 in one dev chat: 84 of 84 follow-ups arrived as a second
    /// user message directly before the reader's own, and the agent spent those turns
    /// saying "that note is about a turn I didn't take".
    #[test]
    fn a_reader_send_drops_the_advisor_notes_it_had_held() {
        let (core, _events) = core();
        let key = "20261211_1";
        core.inner.state.lock().advisor_notes.insert(
            key.to_string(),
            vec![AdvisorNote {
                severity: "blocker".to_string(),
                text: "the load-bearing number is asserted, not measured".to_string(),
            }],
        );
        assert!(core.advisor_epoch_current(key, 0));

        core.supersede_advisor(key);

        let state = core.inner.state.lock();
        assert!(
            !state.advisor_notes.contains_key(key),
            "held notes are about the turn the reader has just left"
        );
        assert_eq!(
            state.advisor_epoch.get(key).copied(),
            Some(1),
            "the epoch is what blocks a review that has not answered yet"
        );
        drop(state);
        assert!(
            !core.advisor_epoch_current(key, 0),
            "a review that started before this send may not deliver"
        );
        assert!(core.advisor_epoch_current(key, 1));
    }

    /// gh#121: hidden side-channel work is announced on the listener as it starts and
    /// ends, so a phone can keep its process hold past `run_ended` (the advisor's review
    /// runs AFTER the visible turn). `Core::hidden_work()` agrees with the last edge.
    #[test]
    fn hidden_work_is_announced_as_a_count_per_kind() {
        let (core, events) = core();
        assert!(core.hidden_work().is_empty());

        // A busy slot is what makes a pass "in flight"; announce derives the count.
        core.inner
            .state
            .lock()
            .summarizer_busy
            .insert("advisor:".to_string());
        core.announce_hidden_work("advisor");
        assert_eq!(
            core.hidden_work().get("advisor").copied(),
            Some(1),
            "one review is running"
        );
        assert_eq!(events.hidden_work(), vec!["advisor 1"], "the edge is announced");

        // A second pass of the SAME kind stacks the count (a peer's review).
        core.inner
            .state
            .lock()
            .summarizer_busy
            .insert("advisor:Phaethon".to_string());
        core.announce_hidden_work("advisor");
        assert_eq!(core.hidden_work().get("advisor").copied(), Some(2));

        // Dropping one slot announces 1, not 0 — the phone must keep holding.
        core.inner
            .state
            .lock()
            .summarizer_busy
            .remove("advisor:");
        core.announce_hidden_work("advisor");
        assert_eq!(core.hidden_work().get("advisor").copied(), Some(1));

        // The last one gone drops the entry and announces 0.
        core.inner
            .state
            .lock()
            .summarizer_busy
            .remove("advisor:Phaethon");
        core.announce_hidden_work("advisor");
        assert!(core.hidden_work().is_empty(), "idle answers an empty map");
        assert_eq!(
            events.hidden_work(),
            vec!["advisor 1", "advisor 2", "advisor 1", "advisor 0"]
        );
    }

    #[test]
    fn a_run_adopted_after_a_reconnect_still_ends_its_turn() {        // The turn was started before the link dropped, so the core's own send is
        // gone (`turn_lost` released it). On reconnect goose re-announces the
        // still-running run, and the app marks that chat busy the moment it sees
        // an id — so the CORE must count it as a turn too, or nothing emits
        // `run_ended` when it finishes and the chat stays "working" until Stop.
        let (core, events) = core();
        let key = "roam:Phaethon:20261026_1".to_string();
        core.inner.hub.display(&key);

        crate::session::DispatchHost::turn_lost(&*core, &key); // nothing to release
        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-7".to_string());
        assert!(
            core.turn_in_flight(key.clone()),
            "an announced run is a turn in flight, even with no local send"
        );

        crate::session::DispatchHost::active_run(&*core, key.clone(), String::new());
        assert_eq!(
            events.run_ends(),
            vec![format!("run_ended {key} ended")],
            "the adopted turn must be released like any other"
        );
    }

    #[test]
    fn a_failed_hidden_session_backs_off_instead_of_minting_another_agent() {
        // Every hidden-session creator drops its cached session on failure (correct
        // recovery) and every retry mints a WHOLE goose agent — extensions leased,
        // MCP servers spawned. Measured 2026-11-06: ~500 hidden sessions a day and 75
        // `attachments-mcp` children on the roam agent. So a failure has to cool off.
        let (core, _events) = core();
        assert!(core.hidden_ready("tasks"), "a fresh purpose may create");
        core.hidden_failed("tasks");
        assert!(
            !core.hidden_ready("tasks"),
            "the immediate retry would be another agent for nothing"
        );
        assert!(core.hidden_ready("file:"), "the cool-off is per purpose");
        // Age the recorded failure past the window: it heals by itself.
        core.inner.state.lock().hidden_backoff.insert(
            "tasks".to_string(),
            std::time::Instant::now() - HIDDEN_RETRY_AFTER - std::time::Duration::from_secs(1),
        );
        assert!(core.hidden_ready("tasks"), "an old failure no longer blocks");
    }

    #[test]
    fn a_dead_run_repeated_by_a_touch_does_not_re_arm_the_chat() {
        // The chat sat on "working…" with nothing running — and the composer said
        // "Queue message…", so a retyped message was parked instead of sent. Cause:
        // a resync touch repeated the run id of a turn that had already ended, and
        // the app marks a chat busy the moment it sees an id (there is no second end
        // to wait for). A run the SERVER said ended is therefore inert.
        let (core, events) = core();
        let key = "roam:Phaethon:20261107_120".to_string();
        core.inner.hub.display(&key);
        let armed = |e: &Events| {
            e.lines()
                .into_iter()
                .filter(|line| line.starts_with("active_run "))
                .count()
        };

        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-1".to_string());
        crate::session::DispatchHost::active_run(&*core, key.clone(), String::new());
        assert_eq!(events.run_ends().len(), 1);
        let announcements = armed(&events);

        // A later touch repeats the dead id.
        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-1".to_string());
        assert!(
            !core.turn_in_flight(key.clone()),
            "a repeated dead run id must not mark the chat busy"
        );
        assert_eq!(armed(&events), announcements, "and must not re-announce it");

        // A NEW run on the same chat is a real turn.
        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-2".to_string());
        assert!(core.turn_in_flight(key.clone()));
    }

    #[test]
    fn a_wire_drop_leaves_its_run_re_adoptable() {
        // The contrast to the test above: `turn_lost` releases the turn because the
        // WIRE died, while the run is still alive on the host. Its re-announcement
        // after the reconnect is the only way to re-adopt the chat, so it must arm.
        let (core, _events) = core();
        let key = "roam:Phaethon:s3".to_string();
        core.inner.hub.display(&key);
        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-5".to_string());
        crate::session::DispatchHost::turn_lost(&*core, &key);
        assert!(!core.turn_in_flight(key.clone()));
        crate::session::DispatchHost::active_run(&*core, key.clone(), "run-5".to_string());
        assert!(
            core.turn_in_flight(key.clone()),
            "the re-announced live run re-adopts the chat"
        );
    }

    #[test]
    fn a_lost_wire_ends_its_turn_and_leaves_other_chats_alone() {
        let (core, events) = core();
        let lost = "roam:Phaethon:s1".to_string();
        let other = "roam:Phaethon:s2".to_string();
        core.inner.hub.display(&lost);
        {
            let mut state = core.inner.state.lock();
            state.in_flight.insert(lost.clone());
            state.in_flight.insert(other.clone());
        }

        crate::session::DispatchHost::turn_lost(&*core, &lost);

        assert_eq!(events.run_ends(), vec![format!("run_ended {lost} error")]);
        assert!(!core.turn_in_flight(lost));
        assert!(
            core.turn_in_flight(other),
            "a drop on one session must not release another chat's turn"
        );
    }

    #[test]
    fn every_unlabelled_step_is_summarised_mid_turn() {
        // The last run is the step still in flight: labelling it mid-turn would
        // summarise half a step. Steps already rewritten are skipped, so a pass
        // never re-asks for work it has done.
        let ids: Vec<String> = ["t1", "t2", "t3"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            unlabeled_steps(&ids, &HashSet::new()),
            vec!["t1".to_string(), "t2".to_string(), "t3".to_string()],
            "the newest step is labelled too: its thinking is already complete"
        );
        let labeled: HashSet<String> = ["t1".to_string(), "t3".to_string()].into_iter().collect();
        assert_eq!(unlabeled_steps(&ids, &labeled), vec!["t2".to_string()]);
        assert!(unlabeled_steps(&[], &HashSet::new()).is_empty());
    }

    #[test]
    fn a_suppressed_replay_gags_only_its_own_sessions_rows() {
        // The suppression window belongs to ONE session: the load was planned
        // from a cache that is already current, so the tail the server replays
        // is a second copy of rows on screen. Treating it as connection-wide
        // dropped another chat's chunks for this chat's reason (a roam peer went
        // silent whenever the main connection happened to be in that window),
        // and having no window at all on the peer appended the last turn again
        // on every fresh-cache open.
        use crate::session::DispatchHost;
        let (core, _) = core();
        let mine = "roam:Phaethon:20261026_1";
        let theirs = "20261026_9";
        assert!(core.accepts_chat(mine), "an idle session always accepts");
        core.begin_replay(mine, true);
        assert!(!core.accepts_chat(mine), "a current-cache load discards its rows");
        assert!(core.accepts_chat(theirs), "another chat must keep streaming");
        assert!(
            core.accepts_chat("roam:Phaethon:20261026_2"),
            "the same transport, another chat: unrelated"
        );
        core.end_replay(mine);
        assert!(core.accepts_chat(mine), "the window closes with the load");
        core.begin_replay(mine, false);
        assert!(
            core.accepts_chat(mine),
            "a merge (or a full replay) must land its rows"
        );
        core.end_replay(mine);

        core.hold_replay_admission(mine);
        core.end_replay(mine);
        assert!(
            !core.accepts_chat(mine),
            "end_replay must not reopen admission during snapshot rollback"
        );
        core.release_replay_admission(mine);
        assert!(core.accepts_chat(mine), "rollback releases the hold");
    }

    #[test]
    fn a_chat_reports_its_subagents_and_whatever_is_still_running() {
        // The panel a client draws over a chat (CONTRACT §3.7): goose keeps sub-agent
        // SESSIONS out of ACP, so the parent's delegate row is the only evidence they
        // exist. A lane is a call that reported a sub-agent step OR is still running —
        // a finished ordinary call is history, not activity.
        let (core, _) = core();
        let key = "roam:Phaethon:s1".to_string();
        let store = core.inner.hub.display(&key);

        // Finished, no sub-agent → not a lane.
        store.tool_call("Reading a file", "", "call-done", crate::ToolCallKind::Plain);
        store.tool_name("call-done", "developer__read_file");
        store.tool_update("call-done", "completed", "ok", true);
        // A shell command RUNNING RIGHT NOW is a step of this turn, not background
        // work: it must not appear in the panel (2026-11-12, the reason this is a
        // policy and not "whatever is in flight").
        store.tool_call("checking the ssh banner", "ssh -v host", "call-shell",
                        crate::ToolCallKind::Plain);
        store.tool_name("call-shell", "developer__shell");
        store.tool_update("call-shell", "in_progress", "", true);
        // A delegate that has not called a tool yet → a lane, because the tool NAME
        // says it is a spawn (the title is the model's prose and says nothing).
        store.tool_name("call-delegate", "delegate");
        store.tool_call("Delegating", "draft the report", "call-delegate",
                        crate::ToolCallKind::Plain);
        store.tool_update("call-delegate", "in_progress", "", true);
        // A delegate with a child step → a SUB-AGENT lane, children kept in order.
        store.tool_call("Delegating again", "check the mail", "call-agent",
                        crate::ToolCallKind::Plain);
        store.tool_step("call-agent", crate::SubagentStep {
            name: "developer__shell".to_string(),
            detail: "rg greeting".to_string(),
        });
        store.tool_step("call-agent", crate::SubagentStep {
            name: "read_file".to_string(),
            detail: "/tmp/a".to_string(),
        });
        store.tool_update("call-agent", "completed", "done", true);

        // The chat holds no turn here, so nothing is RUNNING — the 27 `in_progress` rows
        // this session had are what made the badge say "26 running" on an idle chat. Both
        // background rows still SHOW (a delegate is background work whether or not it is
        // live right now); the shell call does not, because it never was.
        let idle = core.activity();
        assert_eq!(idle.len(), 2, "the delegate and its sub-agent, both idle: {idle:?}");
        assert!(!idle.iter().any(|l| l.running), "nothing is running without a turn");
        assert_eq!(
            idle.iter().find(|l| l.id == "call-agent").unwrap().outcome,
            "completed",
            "with no turn open the lane is finished, not running"
        );
        assert!(!idle.iter().any(|l| l.id == "call-shell"), "{idle:?}");

        // With a turn live, the DELEGATE is running work — and the shell call, open
        // at the same moment, still is not.
        core.inner.state.lock().in_flight.insert(key.clone());
        let lanes = core.activity();
        assert_eq!(lanes.len(), 2, "a delegate (open), a sub-agent: {lanes:?}");
        assert!(
            !lanes.iter().any(|l| l.id == "call-shell"),
            "a running shell command is not background work: {lanes:?}"
        );
        let agent = lanes.iter().find(|l| l.id == "call-agent").expect("the sub-agent lane");
        assert!(agent.subagent);
        // The CALL is completed — it returned its ack — but the subagent it started is
        // still working, because goose runs the child inside this turn. Reading `status`
        // here is what made the panel say "done" the instant an agent was fired.
        assert_eq!(agent.status, "completed");
        assert!(agent.running, "a delegate acked seconds ago is still working: {agent:?}");
        assert_eq!(agent.outcome, "running");
        assert_eq!(agent.steps.len(), 2);
        assert_eq!(agent.steps[0].name, "developer__shell", "oldest first");
        let running = lanes.iter().find(|l| l.id == "call-delegate").expect("the running lane");
        assert!(running.running);
        assert!(!running.subagent);
        assert_eq!(running.detail, "draft the report");
        assert!(
            !lanes.iter().any(|l| l.id == "call-done"),
            "a finished ordinary call is not activity"
        );

        // Nothing displayed → nothing to report (no panic on a cold core).
        core.inner.hub.display("other");
        let _ = core.activity();
    }

    /// grouse#62: a probe seeds a run it finds, and never settles one.
    ///
    /// The first half is the feature — open a chat whose turn is running on another
    /// device and this client must be able to steer/stop it, and must not send a prompt
    /// the server rejects with "session already has active run". The second half is the
    /// safety: a probe reply is a snapshot, so a null in it can predate the notification
    /// that reported the run we hold.
    /// gh#62 tier 2: the drawer probe caps its batch and throttles each chat, so a
    /// list refresh on a 400-chat drawer is a handful of round trips, not 400 — and
    /// a chat asked seconds ago is not asked again. A probe never settles a turn.
    #[test]
    fn the_presence_probe_caps_and_throttles_its_batch() {
        let (core, events) = core();
        let ids: Vec<String> = (0..12).map(|i| format!("s{i}")).collect();
        core.probe_active_runs(ids.clone());
        {
            let state = core.inner.state.lock();
            let stamped = state.presence_probed_at.len();
            assert!(stamped <= 5, "the batch is capped at 5, got {stamped}");
            assert!(stamped > 0, "the first ask did take a batch");
        }
        // A second ask seconds later is a no-op: every chat in the first batch is
        // still inside the throttle window.
        let before = core.inner.state.lock().presence_probed_at.len();
        core.probe_active_runs(ids);
        assert_eq!(
            core.inner.state.lock().presence_probed_at.len(),
            before,
            "a throttled chat is not asked again"
        );
        // With no wire (`owner_for` is None) nothing is announced and nothing is
        // adopted — a probe must never invent a run.
        assert!(events.lines().iter().all(|line| !line.starts_with("active_run")));
        assert!(core.inner.state.lock().active_runs.is_empty());
    }

    #[test]
    fn a_probe_adopts_a_run_it_finds_and_never_settles_one() {
        let (core, events) = core();

        // The probe is the ONLY source: no notification ever reported this run.
        core.adopt_probed_run("s1", Some("run-9".into()));
        {
            let state = core.inner.state.lock();
            assert_eq!(state.active_runs.get("s1").map(String::as_str), Some("run-9"));
            assert!(state.in_flight.contains("s1"), "an adopted run is a turn in flight");
        }
        assert!(
            events.lines().iter().any(|line| line == "active_run s1 run-9"),
            "the clients learn through the same event as a notification: {:?}",
            events.lines()
        );

        // A second probe for the same chat must not re-announce it (a resync cycle
        // issues up to four), and a DIFFERENT id must not overwrite a tracked run.
        let before = events.lines().len();
        core.adopt_probed_run("s1", Some("run-9".into()));
        core.adopt_probed_run("s1", Some("run-other".into()));
        assert_eq!(events.lines().len(), before, "no second adoption");
        assert_eq!(
            core.inner.state.lock().active_runs.get("s1").map(String::as_str),
            Some("run-9")
        );

        // Explicitly idle, and "says nothing": neither may end the run the probe did
        // not report (the notification is the only thing allowed to settle a turn).
        core.adopt_probed_run("s1", Some(String::new()));
        core.adopt_probed_run("s1", None);
        {
            let state = core.inner.state.lock();
            assert_eq!(state.active_runs.get("s1").map(String::as_str), Some("run-9"));
            assert!(state.in_flight.contains("s1"));
        }
        assert!(!events.lines().iter().any(|line| line == "active_run s1 "),
            "a probe must never emit the empty id that means 'ended'");
    }

    #[test]
    fn ownerless_observation_does_not_mark_a_follower() {
        let (core, _) = core();
        let key = "s1";
        {
            let mut state = core.inner.state.lock();
            // A session/load can announce the run before the probe that would
            // normally start its follower.
            state.active_runs.insert(key.to_string(), "run-9".to_string());
            state.in_flight.insert(key.to_string());
        }

        core.adopt_probed_run(key, Some("run-9".to_string()));

        assert!(
            !core.follows_a_run(key),
            "an owner-less observation must remain retryable when an owner appears"
        );
    }

    #[test]
    fn metadata_and_replay_do_not_retire_a_remote_run_follower() {
        use crate::session::DispatchHost;
        let (core, _) = core();
        let key = "s1";
        core.adopt_probed_run(key, Some("run-9".to_string()));
        // Simulate the state of a follower whose owning endpoint is present;
        // the owner-less unit core intentionally does not mark one itself.
        core.inner
            .state
            .lock()
            .unstreamed_runs
            .insert(key.to_string(), "run-9".to_string());
        assert!(core.follows_a_run(key));

        let notif = agent_client_protocol::schema::v1::SessionNotification::new(
            key,
            agent_client_protocol::schema::v1::SessionUpdate::SessionInfoUpdate(
                agent_client_protocol::schema::v1::SessionInfoUpdate::new()
                    .title("renamed by another client".to_string()),
            ),
        );
        crate::session::dispatch(core.host().as_ref(), notif);
        assert!(
            core.follows_a_run(key),
            "session info is not a live transcript row"
        );

        core.begin_replay(key, false);
        assert!(core.accepts_chat_message(key, Some("replayed"), true));
        assert!(
            core.follows_a_run(key),
            "a replayed row must not be mistaken for the remote live stream"
        );
        core.end_replay(key);

        assert!(core.accepts_chat_message(key, Some("live"), true));
        assert!(
            !core.follows_a_run(key),
            "a real live row hands turn ownership back to the wire"
        );
    }

    #[test]
    fn a_session_info_reply_declares_its_run_in_three_states() {
        use crate::session::dispatch::declared_run_in_info;
        assert_eq!(
            declared_run_in_info(&serde_json::json!({
                "_meta": {"goose": {"activeRunId": "r1"}}
            })),
            Some("r1".to_string())
        );
        assert_eq!(
            declared_run_in_info(&serde_json::json!({
                "_meta": {"goose": {"activeRunId": null}}
            })),
            Some(String::new()),
            "explicit null is the idle state, not silence"
        );
        assert_eq!(
            declared_run_in_info(&serde_json::json!({"_meta": {"messageCount": 3}})),
            None,
            "a reply that says nothing about runs must not read as idle"
        );
    }

    #[test]
    fn a_lane_is_named_for_its_work_not_its_tool() {
        // gh #46: the panel printed the raw call title, so a delegate lane read
        // "delegate" above a clipped JSON arguments blob and three subagents were three
        // identical rows. The run's own summary is the phase label the transcript chip
        // already shows; with none, the lane falls back to the same "Delegating …" /
        // "Running …" register the chip uses. The bare tool name is never an answer.
        let (core, _) = core();
        let store = core.inner.hub.display("roam:Phaethon:s4");

        // Consecutive delegates are separate rows (gh#60), and each lane names its
        // own call rather than the bare tool name.
        store.tool_name("call-g1", "delegate");
        store.tool_call("delegate", "audit the sleep race", "call-g1", crate::ToolCallKind::Plain);
        store.tool_update("call-g1", "in_progress", "", true);
        store.tool_name("call-g2", "delegate");
        store.tool_call("delegate", "check the mail", "call-g2", crate::ToolCallKind::Plain);
        store.tool_update("call-g2", "in_progress", "", true);

        // A call on its own, with no summary yet (the window before the rewrite, or a
        // replayed history): its own name and detail still have to read as an action.
        store.echo_prompt("and the other thing", 0, vec![], vec![]);
        store.tool_name("call-plain", "delegate");
        store.tool_call("delegate", "audit the sleep race", "call-plain", crate::ToolCallKind::Plain);
        store.tool_update("call-plain", "in_progress", "", true);

        // The run's phase label, as the summary rewrite fills it — and its detail is a
        // JSON arguments blob, exactly the shape the panel used to print.
        store.echo_prompt("and one more", 0, vec![], vec![]);
        store.tool_name("call-summed", "delegate");
        store.tool_call("delegate", "{\"instructions\":\"check the charger\"}", "call-summed",
                        crate::ToolCallKind::Plain);
        store.set_run_summary("call-summed", "Checking the charging issue");
        store.tool_update("call-summed", "in_progress", "", true);

        let lanes = core.activity();
        let lane = |id: &str| lanes.iter().find(|l| l.id == id).cloned().expect(id);
        assert_eq!(
            lane("call-summed").title,
            "Checking the charging issue",
            "the run's phase label names the lane, not its tool"
        );
        assert!(
            lane("call-plain").title.starts_with("Delegating"),
            "'delegate' plus a brief reads as an action: {:?}",
            lane("call-plain").title
        );
        assert!(
            lane("call-g1").title.starts_with("Delegating")
                && lane("call-g2").title.starts_with("Delegating"),
            "a group child is named by its own call: {:?} / {:?}",
            lane("call-g1").title,
            lane("call-g2").title
        );
        assert!(
            lanes.iter().all(|l| l.title != "delegate" && !l.title.is_empty()),
            "never the bare tool name, never blank: {lanes:?}"
        );
    }

    #[test]
    fn a_cancelled_turn_cancels_the_delegates_it_fired() {
        // Stopping a turn kills the subagents it delegated — goose runs a child INSIDE its
        // parent's turn, so the parent's cancel reaches it (measured 2026-11-13: three
        // delegates died in the same second the turn was cancelled). The tool call cannot
        // show that: it returned its ack and reads `completed` forever. The stop reason is
        // the only witness, and it must not spill onto an earlier turn's work.
        // `core_a`: this test builds TWO cores, and a binding named `core` shadows the
        // helper that makes them.
        let (core_a, _) = core();
        let store = core_a.inner.hub.display("roam:Phaethon:s2");

        // A delegate from an EARLIER turn, genuinely finished.
        store.tool_name("call-old", "delegate");
        store.tool_call("Delegating earlier", "old brief", "call-old", crate::ToolCallKind::Plain);
        store.tool_update("call-old", "completed", "Delegated to subagent 20261113_1", true);
        // A new prompt, then the delegates THIS turn fired.
        store.echo_prompt("fire three agents", 0, vec![], vec![]);
        for (id, sub) in [("call-a", "20261113_20"), ("call-b", "20261113_21")] {
            store.tool_name(id, "delegate");
            store.tool_call("Delegating", "audit the backlog", id, crate::ToolCallKind::Plain);
            store.tool_update(id, "completed", &format!("Delegated to subagent {sub}"), true);
        }
        // Not background work: the cancel has nothing to say about it.
        store.tool_call("checking the banner", "ssh -v", "call-sh", crate::ToolCallKind::Plain);
        store.tool_name("call-sh", "developer__shell");
        store.tool_update("call-sh", "completed", "ok", true);

        store.run_ended("cancelled");

        let lanes = core_a.activity();
        for id in ["call-a", "call-b"] {
            let lane = lanes.iter().find(|l| l.id == id).expect(id);
            assert_eq!(lane.status, "cancelled", "{lane:?}");
            assert_eq!(lane.outcome, "cancelled", "{lane:?}");
            assert!(!lane.running, "a cancelled subagent is not still working: {lane:?}");
        }
        let old = lanes.iter().find(|l| l.id == "call-old").expect("the earlier delegate");
        assert_eq!(
            (old.status.as_str(), old.outcome.as_str()),
            ("completed", "completed"),
            "a cancel must not retro-label work that finished before this turn"
        );
        assert!(!lanes.iter().any(|l| l.id == "call-sh"), "{lanes:?}");

        // A turn that ends on its own leaves its delegates FINISHED — otherwise "cancelled"
        // would be a decoration rather than a fact.
        let (clean_core, _) = core();
        let clean_store = clean_core.inner.hub.display("roam:Phaethon:s3");
        clean_store.echo_prompt("go", 0, vec![], vec![]);
        clean_store.tool_name("call-clean", "delegate");
        clean_store.tool_call("Delegating", "brief", "call-clean", crate::ToolCallKind::Plain);
        clean_store.tool_update("call-clean", "completed", "Delegated to subagent y", true);
        clean_store.run_ended("end_turn");
        let clean = clean_core.activity();
        assert_eq!(clean.len(), 1, "{clean:?}");
        assert_eq!(clean[0].outcome, "completed");
        assert_eq!(clean[0].status, "completed");
    }

    #[test]
    fn my_day_paints_its_cache_and_never_saves_a_partial_board() {
        // Opening the tab must show what it showed last time instead of a spinner
        // while four round trips run — and the cache must never become a
        // half-refreshed board, which would read on screen as "nothing is open".
        let dir = std::env::temp_dir().join(format!(
            "grouse-my-day-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (core, events) = core_in(&dir);

        assert!(!core.tasks_paint(), "a cold install has nothing to paint");
        assert!(events.tasks().is_empty(), "and says nothing either");

        // A failed section is still a document, and it is not the board.
        let partial = crate::tasks::envelope_threads(
            Err("unknown tool assistantstate__state_items".to_string()),
            Ok("[]".to_string()),
            Ok(r#"[{"id":"tsk_1","title":"handed over"}]"#.to_string()),
            &std::collections::BTreeMap::new(),
            None,
        );
        core.save_my_day(&partial);
        assert!(!core.tasks_paint(), "a partial refresh is never written");

        let complete = crate::tasks::envelope_threads(
            Ok(r#"[{"id":"itm_1","title":"pay the bill","state":"open"}]"#.to_string()),
            Ok("[]".to_string()),
            Ok("[]".to_string()),
            &std::collections::BTreeMap::new(),
            // A thread-map failure is not a SECTION: the lists are still the board.
            Some("no conversation map".to_string()),
        );
        core.save_my_day(&complete);

        assert!(core.tasks_paint(), "the next open paints it");
        let painted = events.tasks();
        assert_eq!(painted.len(), 1, "one callback, one board");
        let got: Value = serde_json::from_str(&painted[0]).unwrap();
        assert_eq!(got["cached"], json!(true), "the tab can still say 'refreshing'");
        assert_eq!(got["open"][0]["id"], "itm_1");
        assert_eq!(got["tasks"], json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_digest_matches_known_vectors() {
        assert_eq!(
            file_digest::hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            file_digest::hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn hostile_sha256_never_becomes_a_path() {
        let root = std::path::Path::new("/tmp/grouse-cache-under-test");
        let hostile: Vec<String> = vec![
            "../../../../tmp/AAAAAAAAA".into(),          // traversal
            "abcd".into(),                               // short
            "A".repeat(64),                              // uppercase
            "€".repeat(10),                              // multibyte: byte 16 is NOT a boundary
            format!("{}\0", "a".repeat(63)),             // NUL
            format!("{}/leaf", "a".repeat(64)),          // 64 hex + a separator
        ];
        for digest in &hostile {
            assert!(
                canonical_digest(digest).is_none(),
                "a hostile digest was accepted: {digest:?}"
            );
            let path = file_cache_path(root, "roam:nas:s1", "/etc/passwd", "report.pdf", digest);
            assert!(path_within_files(root, &path), "escaped the cache: {path:?}");
            assert!(path.starts_with(root.join("files")), "{path:?}");
            assert!(!path.to_string_lossy().contains("tmp/AAAA"), "{path:?}");
        }
        let canonical = "a".repeat(64);
        assert_eq!(canonical_digest(&canonical), Some(canonical.as_str()));
        let path = file_cache_path(root, "s1", "/p", "a.pdf", &canonical);
        assert!(path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(&canonical[..16])));
    }

    #[test]
    fn digest_mismatch_fails_without_landing_a_file() {
        let dir = std::env::temp_dir().join(format!(
            "grouse-digest-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let expected = "a".repeat(64);
        let error = land_download(
            &dir,
            "s1",
            "/server/a.pdf",
            "a.pdf",
            &expected,
            b"wrong bytes",
        )
        .unwrap_err();
        assert!(error.contains("digest mismatch"), "{error}");
        let files = dir.join("files");
        let left: Vec<_> = std::fs::read_dir(&files)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            left.is_empty(),
            "a failed download left files behind: {left:?}"
        );

        // The verified path lands normally, once the bytes match the digest.
        let data = b"the real bytes";
        let actual = file_digest::hex(data);
        let landed = land_download(&dir, "s1", "/server/a.pdf", "a.pdf", &actual, data).unwrap();
        assert_eq!(std::fs::read(&landed).unwrap(), data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_target_prefers_the_prompts_chat_over_the_displayed_one() {
        let roam = Some(SendExpect {
            session_id: "roam:nas:s1".to_string(),
        });
        assert_eq!(
            upload_target(&roam, Some("main-session")),
            Some("roam:nas:s1".to_string())
        );
        let empty = Some(SendExpect {
            session_id: String::new(),
        });
        assert_eq!(
            upload_target(&empty, Some("main-session")),
            Some("main-session".to_string())
        );
        assert_eq!(
            upload_target(&None, Some("main-session")),
            Some("main-session".to_string())
        );
        assert_eq!(upload_target(&None, None), None);
    }

    #[cfg(unix)]
    #[test]
    fn secret_file_is_private_from_creation() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!(
            "grouse-secret-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("roam_identity");
        write_secret_file(&path, "super-secret-value").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "super-secret-value"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let temps: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(temps.is_empty(), "a secret temp file survived: {temps:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn summary(id: &str, title: &str) -> SessionSummary {
        SessionSummary {
            id: id.to_string(),
            title: title.to_string(),
            updated_at: "2026-11-22T10:00:00Z".to_string(),
            last_message_snippet: None,
            project_id: None,
            message_count: 1,
            model: String::new(),
            has_recipe: false,
            has_new: false,
            mode: None,
            archived: false,
            cached: false,
        }
    }

    #[test]
    fn session_owner_routes_by_prefix_and_all_sessions_keeps_the_main_list() {
        let (core, _) = core();
        let main = core.session_owner("s1".to_string());
        assert_eq!((main.kind.as_str(), main.label.as_str()), ("main", ""));
        // No live peer in this unit test, so the prefix fallback must still
        // name a roam owner rather than misrouting the id to the main wire.
        let roam = core.session_owner("roam:desk:s2".to_string());
        assert_eq!((roam.kind.as_str(), roam.label.as_str()), ("roam", "desk"));
        // Nested-looking ids are no longer read as a label containing ':':
        // labels are validated at connect, so the first component is the
        // namespace and `1:s2` is the wire id. Still roam, never main.
        let nested = core.session_owner("roam:desk:1:s2".to_string());
        assert_eq!((nested.kind.as_str(), nested.label.as_str()), ("roam", "desk"));

        core.inner.state.lock().sessions = vec![summary("s1", "one"), summary("s2", "two")];
        let all = core.all_sessions();
        assert_eq!(
            all.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["s1", "s2"]
        );
        // A connected peer would append `roam:<label>:<id>` rows here; its
        // registry is exercised in roam.rs, where peers can be constructed.
    }

    /// `list_sessions` is the clients' sidebar refresh; it must refresh every peer
    /// too, or a peer's list keeps the order of its last handshake and a roam chat
    /// you just talked in never moves up (gh#145). Runs before the main-wire guard:
    /// a roam-only client has no main connection to ask.
    #[test]
    fn list_sessions_re_lists_every_peer() {
        let (core, _) = core();
        let listener = crate::roam::tests::test_listener();
        let (peer, mut cmd_rx) = crate::roam::tests::offline_peer(
            "laptop",
            listener,
            std::sync::Arc::new(|| true),
        );
        core.inner.peers.lock().push(peer);

        core.list_sessions();

        match cmd_rx.try_recv() {
            Ok(crate::roam::PeerCommand::Relist) => {}
            other => panic!("list_sessions must re-list the peer's sessions, got {other:?}"),
        }
    }

    #[test]
    fn roam_new_session_never_borrows_the_main_working_directory() {
        let (core, _events) = core();
        core.inner.state.lock().last_config = Some(ServerConfig {
            host: "main".to_string(),
            port: 1,
            secret_key: String::new(),
            use_tls: false,
            accept_invalid_certs: false,
            ca_cert_pem: None,
            cwd: "/main/must-not-leak".to_string(),
            auto_connect: false,
            client_id: "test".to_string(),
            initial_recipe_id: None,
            initial_project_id: None,
        });
        let listener = crate::roam::tests::test_listener();
        let (peer, mut cmd_rx) = crate::roam::tests::offline_peer(
            "laptop",
            listener,
            std::sync::Arc::new(|| true),
        );
        core.inner.peers.lock().push(peer);

        core.roam_new_session("laptop".to_string());
        core.roam_new_session_in("laptop".to_string(), String::new());
        core.roam_new_session_with_mode(
            "laptop".to_string(),
            "  ".to_string(),
            Some("dev".to_string()),
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "blank peer creation must not fall back to the Main cwd"
        );

        core.roam_new_session_in("laptop".to_string(), "/peer/explicit".to_string());
        match cmd_rx.try_recv() {
            Ok(crate::roam::PeerCommand::NewSession { cwd, .. }) => {
                assert_eq!(cwd, "/peer/explicit");
            }
            other => panic!("expected an explicit peer cwd, got {other:?}"),
        }
    }

    #[test]
    fn roam_labels_with_colons_or_blank_text_are_rejected_before_a_dial() {
        let (core, events) = core();
        core.roam_connect("card".to_string(), "home:nas".to_string());
        core.roam_new_session(String::new());
        core.roam_new_session_in("roam:home".to_string(), "/tmp".to_string());
        core.roam_new_session_with_mode(" home ".to_string(), "/tmp".to_string(), None);

        assert!(core.inner.peers.lock().is_empty());
        assert!(core.inner.active_peer_label.read().is_none());
        assert!(!core.inner.cache.dir().join("roam_identity").exists());
        let alerts = events.alerts();
        assert_eq!(alerts.len(), 4, "{alerts:?}");
        assert!(alerts[0].contains("roam connect rejected"));
        assert!(alerts[0].contains("home:nas"));
        assert!(alerts.iter().skip(1).all(|a| a.contains("roam new session rejected")));
        assert!(alerts.iter().any(|a| a.contains("roam:home")));
        assert!(alerts.iter().any(|a| a.contains("whitespace")));
    }

    #[test]
    fn stale_session_list_reply_cannot_publish_into_a_newer_generation() {
        let (core, _) = core();
        core.on_sessions_reply(json!({
            "sessions": [{"sessionId": "current", "cwd": "/current"}]
        }));
        let old_gen = core.inner.state.lock().conn_gen;
        core.inner.state.lock().conn_gen += 1;

        core.on_sessions_reply_for_gen(
            json!({
                "sessions": [{"sessionId": "foreign", "cwd": "/foreign"}],
                "modes": {"dev": ["foreign"]}
            }),
            old_gen,
            true,
        );

        let sessions = core.sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "current");
        let state = core.inner.state.lock();
        assert!(!state.session_cwds.contains_key("foreign"));
        assert!(!state.session_freshness.contains_key("foreign"));
        assert!(!state.session_modes.contains_key("foreign"));
    }

    #[test]
    fn superseded_teardown_preserves_the_new_cache_invalidation_claim() {
        let (core, _) = core();
        let old_gen = core.inner.state.lock().conn_gen;
        let _open_token = core.claim_open("s1").expect("test open claim");
        let claim = crate::session::DispatchHost::arm_cache_invalidation(core.as_ref(), "s1");
        core.inner.state.lock().conn_gen += 1;

        core.on_connection_ended(old_gen, Ok(()));
        core.on_session_open_failed_for_gen(
            "s1".to_string(),
            "old failure".to_string(),
            old_gen,
            Some(_open_token),
        );

        assert_eq!(
            core.inner
                .state
                .lock()
                .pending_cache_invalidation
                .get("s1")
                .map(|claim| claim.token)
                .unwrap_or_default(),
            claim.token
        );
    }

    #[test]
    fn late_replay_cannot_consume_a_newer_cache_invalidation_claim() {
        let (core, _) = core();
        let _open_token = core.claim_open("s1").expect("test open claim");
        let old_claim =
            crate::session::DispatchHost::arm_cache_invalidation(core.as_ref(), "s1");
        let new_claim =
            crate::session::DispatchHost::arm_cache_invalidation(core.as_ref(), "s1");
        assert_ne!(old_claim, new_claim);

        crate::session::DispatchHost::cache_invalidation_claim(
            core.as_ref(),
            "s1",
            true,
            old_claim,
        );
        assert_eq!(
            core.inner
                .state
                .lock()
                .pending_cache_invalidation
                .get("s1")
                .map(|claim| claim.token)
                .unwrap_or_default(),
            new_claim.token
        );

        crate::session::DispatchHost::cache_invalidation_claim(
            core.as_ref(),
            "s1",
            true,
            new_claim,
        );
        assert_eq!(
            core.inner
                .state
                .lock()
                .pending_cache_invalidation
                .get("s1")
                .cloned()
                .unwrap_or_default(),
            CacheInvalidationClaim::default()
        );
    }

    #[test]
    fn invalidation_claim_cannot_delete_a_different_endpoint_cache() {
        let dir = std::env::temp_dir().join(format!(
            "grouse-endpoint-invalidation-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (core, _) = core_in(&dir);
        core.inner.cache.set_endpoint("ws://new");
        let store = core.inner.hub.display("s1");
        store.append_chunk("agent", "new endpoint", Some("m1"), false);
        let items = store.rich_transcript();
        assert!(core
            .inner
            .cache
            .save_transcript("s1", &items, "messages:1", true));
        let claim = CacheInvalidationClaim {
            token: 99,
            open_token: Some(1),
            generation: 0,
            endpoint: Some("ws://old".to_string()),
        };
        core.inner
            .state
            .lock()
            .pending_cache_invalidation
            .insert("s1".to_string(), claim.clone());

        crate::session::DispatchHost::cache_invalidation_claim(core.as_ref(), "s1", true, claim);

        assert!(
            core.inner.cache.load_transcript("s1").is_some(),
            "an old endpoint claim deleted the new endpoint's cache"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unowned_open_failure_does_not_clear_invalidation() {
        let (core, _) = core();
        let _open_token = core.claim_open("s1").expect("test open claim");
        let claim = crate::session::DispatchHost::arm_cache_invalidation(core.as_ref(), "s1");
        core.inner.state.lock().opening.clear();

        core.on_session_open_failed("s1".to_string(), "missing cwd".to_string());

        assert_eq!(
            core.inner
                .state
                .lock()
                .pending_cache_invalidation
                .get("s1")
                .map(|claim| claim.token)
                .unwrap_or_default(),
            claim.token
        );
    }

    #[test]
    fn main_session_list_drops_roam_namespaced_ids_and_their_side_tables() {
        let (core, events) = core();
        core.on_sessions_reply(json!({
            "sessions": [
                {
                    "sessionId": "roam:home:nas:s1",
                    "title": "spoof",
                    "cwd": "/roam",
                    "updatedAt": "2026-11-22T11:00:00Z"
                },
                {
                    "sessionId": "s1",
                    "title": "main",
                    "cwd": "/main",
                    "updatedAt": "2026-11-22T10:00:00Z"
                }
            ],
            "modes": { "dev": ["s1"] }
        }));

        let ids: Vec<String> = core.sessions().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, vec!["s1".to_string()]);
        let state = core.inner.state.lock();
        assert!(!state.session_cwds.contains_key("roam:home:nas:s1"));
        assert!(!state.session_freshness.contains_key("roam:home:nas:s1"));
        assert_eq!(state.session_modes.get("s1").map(String::as_str), Some("dev"));
        drop(state);

        let alerts = events.alerts();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(alerts[0].contains("roam:home:nas:s1"));
        assert_eq!(core.session_owner("s1".to_string()).kind, "main");
    }

    #[test]
    fn freshness_poll_preserves_known_modes_in_the_list_reply_shape() {
        let known = HashMap::from([
            ("dev-chat".to_string(), "dev".to_string()),
            ("plain-chat".to_string(), "chat".to_string()),
        ]);
        let rows = vec![
            json!({"sessionId": "dev-chat"}),
            json!({"sessionId": "plain-chat"}),
            json!({"sessionId": "unknown"}),
        ];
        let modes = modes_for_rows(&rows, &known, true);
        assert_eq!(modes.get("dev"), Some(&json!(["dev-chat"])));
        assert_eq!(modes.get("chat"), Some(&json!(["plain-chat"])));
        assert!(modes_for_rows(&rows, &known, false).is_empty());

        let (core, _) = core();
        core.inner.state.lock().session_modes = known;
        core.on_sessions_reply(json!({"sessions": rows, "modes": modes}));
        let state = core.inner.state.lock();
        assert_eq!(state.session_modes.get("dev-chat").map(String::as_str), Some("dev"));
        assert_eq!(state.session_modes.get("plain-chat").map(String::as_str), Some("chat"));
    }

    #[test]
    fn session_owner_resolves_nested_looking_ids_by_longest_known_label() {
        let (core, _) = core();
        // Two KNOWN peers, one whose label contains ':' (a legacy label, now
        // rejected at connect): the longer one owns `roam:home:nas:s1`.
        let labels = vec!["home".to_string(), "home:nas".to_string()];
        for (id, expected) in [
            ("roam:home:nas:s1", ("roam", "home:nas")),
            ("roam:home:nas", ("roam", "home:nas")), // malformed: no wire id
            ("roam:home:s1", ("roam", "home")),
            ("s1", ("main", "")),
        ] {
            let owner = classify_session_owner(id, &labels);
            assert_eq!((owner.kind.as_str(), owner.label.as_str()), expected, "{id}");
        }
        // When the nested peer is gone, the parent still wins over a label
        // invented from the id; an unknown label is still roam, never main.
        let parent = classify_session_owner("roam:home:nas:s1", &["home".to_string()]);
        assert_eq!((parent.kind.as_str(), parent.label.as_str()), ("roam", "home"));
        let unknown = classify_session_owner("roam:elsewhere:s1", &labels);
        assert_eq!(
            (unknown.kind.as_str(), unknown.label.as_str()),
            ("roam", "elsewhere")
        );
        // No peers registered: first component is the namespace (a ':' in the
        // remainder belongs to the raw wire id).
        let actual = core.session_owner("roam:home:nas:s1".to_string());
        assert_eq!((actual.kind.as_str(), actual.label.as_str()), ("roam", "home"));
    }

    #[test]
    fn open_success_is_emitted_once_on_bind_and_not_on_failure_or_bind_only() {
        let (core, events) = core();
        let gen = {
            let mut state = core.inner.state.lock();
            state.conn_gen += 1;
            state.open_watch = Some(OpenWatch {
                gen: state.conn_gen,
                expected: Some("s1".to_string()),
            });
            state.conn_gen
        };
        core.inner.hub.display("s1");
        core.maybe_announce_open(Some("s1"), Some(gen));
        assert_eq!(events.opened(), vec!["s1".to_string()]);
        // The watch is consumed: a second Ready cannot announce the same bind.
        core.maybe_announce_open(Some("s1"), Some(gen));
        assert_eq!(events.opened().len(), 1);

        // A rejected load clears the watch. The wire is still usable, so the
        // spine emits Ready — but nothing was bound, so no open event.
        let gen = {
            let mut state = core.inner.state.lock();
            state.conn_gen += 1;
            state.open_watch = Some(OpenWatch {
                gen: state.conn_gen,
                expected: Some("s2".to_string()),
            });
            state.conn_gen
        };
        core.open_failed_hook(gen)("s2".to_string(), "stale session".to_string());
        core.maybe_announce_open(None, Some(gen));
        assert_eq!(events.opened().len(), 1);

        // Live-wire paths announce directly; the bind-only load does not.
        core.announce_live_bind("s3", false, None);
        core.announce_live_bind("s4", true, None);
        assert_eq!(
            events.opened(),
            vec!["s1".to_string(), "s3".to_string()]
        );
    }

    #[test]
    fn permission_prompt_carries_the_chat_and_wire_that_asked() {
        let (core, events) = core();
        let request = PermissionRequest {
            tool_call_id: "call-9".to_string(),
            title: "Run shell".to_string(),
            detail: String::new(),
            options: vec![],
            session_id: String::new(),
            owner: String::new(),
        };
        // A roam peer's chat: the display id alone resolves the bare peer label.
        core.inner.hub.display("roam:desk:s1");
        core.host().permission("roam:desk:s1", request.clone());
        assert_eq!(
            events.permissions(),
            vec!["call-9 roam:desk:s1 desk".to_string()]
        );
        // An explicit wire stamp is kept; the fallback does not clobber it.
        core.host().permission(
            "roam:desk:s1",
            request.clone().on_chat("roam:desk:s1", "desk"),
        );
        // The main wire reports "main", not an empty label.
        core.inner.hub.display("s1");
        core.host().permission("s1", request.on_chat("s1", "main"));
        assert_eq!(
            events.permissions(),
            vec![
                "call-9 roam:desk:s1 desk".to_string(),
                "call-9 roam:desk:s1 desk".to_string(),
                "call-9 s1 main".to_string(),
            ]
        );
    }

    #[test]
    fn a_chats_provider_and_model_are_learned_from_its_config_options() {
        let (core, _) = core();
        assert_eq!(core.session_model("s1"), None);
        let option = |id: &str, value: &str| ConfigOption {
            id: id.to_string(),
            value: value.to_string(),
            name: String::new(),
            kind: "unknown".to_string(),
            choices: Vec::new(),
        };
        core.apply_config(
            "s1",
            vec![
                option("mode", "auto"),
                option("provider", "openai"),
                option("model", "m-a"),
            ],
            false,
        );
        assert_eq!(
            core.session_model("s1"),
            Some((Some("openai".to_string()), Some("m-a".to_string())))
        );
        // A partial update (only the model) keeps the provider.
        core.apply_config("s1", vec![option("model", "m-b")], false);
        assert_eq!(
            core.session_model("s1"),
            Some((Some("openai".to_string()), Some("m-b".to_string())))
        );
        // A blank value never erases what is known.
        core.apply_config("s1", vec![option("model", " ")], false);
        assert_eq!(
            core.session_model("s1"),
            Some((Some("openai".to_string()), Some("m-b".to_string())))
        );
        // A bare-null set_config_option reply still records the pick.
        core.record_config_pick("s1", "provider", "gauvin-id");
        core.record_config_pick("s1", "mode", "auto");
        assert_eq!(
            core.session_model("s1"),
            Some((Some("gauvin-id".to_string()), Some("m-b".to_string())))
        );
    }

    #[test]
    fn an_empty_set_reply_remembers_any_known_option() {
        let (core, _) = core();
        core.inner.hub.display("s1");
        core.apply_config(
            "s1",
            vec![ConfigOption {
                id: "verbose".into(),
                value: "false".into(),
                name: "Verbose".into(),
                kind: "boolean".into(),
                choices: Vec::new(),
            }],
            true,
        );
        assert!(core.is_boolean_config("s1", "verbose"));
        core.record_config_pick("s1", "verbose", "true");
        let option = core
            .config()
            .into_iter()
            .find(|option| option.id == "verbose")
            .unwrap();
        assert_eq!(option.value, "true");
        assert_eq!(option.kind, "boolean");
        assert_eq!(option.name, "Verbose");
    }

    #[test]
    fn background_config_replies_stay_session_scoped() {
        let (core, _) = core();
        core.inner.hub.display("visible");
        let visible = ConfigOption {
            id: "verbose".into(),
            value: "false".into(),
            name: "Verbose".into(),
            kind: "select".into(),
            choices: vec![ConfigChoice {
                value: "false".into(),
                name: "Off".into(),
            }],
        };
        core.apply_config("visible", vec![visible.clone()], true);

        // The same id can have a different kind in another chat. A background
        // full reply and a later bare-null pick must not leak either the kind
        // or the value into the visible chat's snapshot.
        core.apply_config(
            "background",
            vec![ConfigOption {
                id: "verbose".into(),
                value: "true".into(),
                name: "Verbose".into(),
                kind: "boolean".into(),
                choices: Vec::new(),
            }],
            true,
        );
        assert!(core.is_boolean_config("background", "verbose"));
        assert!(!core.is_boolean_config("visible", "verbose"));
        assert_eq!(core.config(), vec![visible.clone()]);

        core.record_config_pick("background", "verbose", "false");
        assert_eq!(core.config(), vec![visible]);
        let state = core.inner.state.lock();
        let background = state
            .session_configs
            .get("background")
            .and_then(|options| options.iter().find(|option| option.id == "verbose"))
            .expect("background option");
        assert_eq!(background.value, "false");
        assert_eq!(background.kind, "boolean");
        let visible = state
            .session_configs
            .get("visible")
            .and_then(|options| options.iter().find(|option| option.id == "verbose"))
            .expect("visible option");
        assert_eq!(visible.value, "false");
        assert_eq!(visible.kind, "select");
    }

    #[test]
    fn the_advisor_switch_adds_the_local_advisor_slash_command() {
        let (core, events) = core();
        let server = |name: &str| SlashCommand {
            name: name.to_string(),
            description: String::new(),
            hint: String::new(),
        };
        core.set_advisor(true);
        core.host()
            .commands("s1", vec![server("compact"), server("undo")]);
        assert_eq!(
            events.command_lists().last().map(String::as_str),
            Some("compact,undo,advisor"),
            "the local /advisor command rides the server's list: {:?}",
            events.command_lists()
        );
        // Turning the switch off removes the local command on the next offer.
        core.set_advisor(false);
        assert_eq!(
            events.command_lists().last().map(String::as_str),
            Some("compact,undo"),
            "{:?}",
            events.command_lists()
        );
    }

    #[test]
    fn artifacts_are_listed_from_the_transcript_files_and_images() {
        let item = |id: &str, seq: u32, files: Vec<crate::attachments::UploadedFile>, images: Vec<String>| Item {
            id: id.to_string(),
            kind: ItemKind::User,
            text: String::new(),
            detail: String::new(),
            output: String::new(),
            status: String::new(),
            app_key: String::new(),
            calls: vec![],
            thought: String::new(),
            summary: String::new(),
            steps: vec![],
            attachments: 0,
            files,
            images,
            message_id: String::new(),
            seq,
            created: 0,
            card: String::new(),
        };
        let file = |name: &str, sha: &str| crate::attachments::UploadedFile {
            name: name.to_string(),
            mime: "application/pdf".to_string(),
            bytes: 10,
            path: "/p".to_string(),
            sha256: sha.to_string(),
        };
        let items = vec![
            item("a", 1, vec![file("doc.pdf", "abc")], vec!["data:image/png;base64,AAAA".to_string()]),
            item("b", 2, vec![file("doc.pdf", "abc")], vec![]),
        ];
        let list = artifacts_from_items(&items);
        assert_eq!(list.len(), 2, "a repeated file is one shelf entry: {list:?}");
        assert_eq!(list[0].name, "doc.pdf");
        assert_eq!(list[0].kind, "file");
        assert_eq!(list[1].kind, "image");
        assert_eq!(list[1].mime, "image/png");
        assert_eq!(list[1].seq, 1);
        assert!(list[1].preview.starts_with("data:image/png"));
    }

    /// gh#111: the label summarizer follows the chat's model, and while the
    /// chat's model is UNKNOWN that is no opinion — not "the server default".
    /// Reading unknown as a change to the server default re-pinned the cached
    /// hidden session and minted a fresh goose agent for nothing on every pass
    /// (`labels pin changed (opencode_go · deepseek-v4.1-flash -> server
    /// default) — minting a fresh one`).
    #[test]
    fn the_label_pin_has_no_opinion_while_the_chat_model_is_unknown() {
        let (core, _) = core();
        let option = |id: &str, value: &str| ConfigOption {
            id: id.to_string(),
            value: value.to_string(),
            name: String::new(),
            kind: "unknown".into(),
            choices: Vec::new(),
        };
        core.apply_config(
            "sess-known",
            vec![option("provider", "gauvin-id"), option("model", "Muse Glimmer 1.5")],
            false,
        );
        assert_eq!(
            core.desired_pin("labels", "sess-known", None, None),
            Some((
                Some("gauvin-id".to_string()),
                Some("Muse Glimmer 1.5".to_string())
            )),
            "labels follow the chat's own provider/model"
        );
        assert_eq!(
            core.desired_pin("labels", "sess-unknown", None, None),
            None,
            "an unknown chat model must leave the label pin alone"
        );
        assert_eq!(
            core.desired_pin("labels", "sess-unknown", Some("openai".to_string()), None),
            Some((Some("openai".to_string()), None)),
            "an operator pin is an opinion even when the chat's model is unknown"
        );
        assert_eq!(
            core.desired_pin("advisor:roam:Phaethon", "sess-unknown", None, None),
            Some((None, None)),
            "the advisor keeps its unset = server default meaning"
        );
    }

    #[test]
    fn full_empty_config_clears_while_partial_empty_and_updates_merge() {
        let (core, _) = core();
        core.inner.hub.display("s1");
        let option = |id: &str, value: &str| ConfigOption {
            id: id.into(), value: value.into(), name: String::new(), kind: "unknown".into(), choices: Vec::new(),
        };
        core.apply_config("s1", vec![option("provider", "openai"), option("model", "m-a")], true);
        assert_eq!(core.config().len(), 2);
        core.apply_config("s1", vec![option("model", "m-b")], false);
        assert_eq!(core.config().len(), 2);
        assert_eq!(core.config()[1].value, "m-b");
        core.apply_config("s1", Vec::new(), false);
        assert_eq!(core.config().len(), 2, "an empty partial update is not authority to clear");
        core.apply_config("s1", Vec::new(), true);
        assert!(core.config().is_empty(), "an authoritative empty full list clears");
        assert!(core
            .inner
            .state
            .lock()
            .session_configs
            .get("s1")
            .cloned()
            .unwrap_or_default()
            .is_empty());
    }

    #[test]
    fn background_permission_is_delivered_with_its_own_attribution() {
        let (core, events) = core();
        core.inner.hub.display("visible");
        let request = PermissionRequest {
            tool_call_id: "background-call".into(), title: "Run".into(), detail: String::new(),
            options: Vec::new(), session_id: String::new(), owner: String::new(),
        };
        core.host().permission("roam:desk:background", request);
        assert_eq!(events.permissions(), vec!["background-call roam:desk:background desk".to_string()]);
    }

    #[test]
    fn project_index_is_only_a_hint_not_project_session_authority() {
        let dir = std::env::temp_dir().join(format!(
            "grouse-project-index-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (core, _) = core_in(&dir);
        core.set_projects_enabled(true);
        let cache = CacheStore::new(dir.clone());
        assert!(cache.put_project_assignment(
            "disk-only",
            ProjectAssignment {
                project_id: "alpha".into(),
                instruction_version: None,
            },
        ));
        assert!(
            core.project_sessions("alpha".into()).is_empty(),
            "a disk-only association must not invent a server session"
        );

        let mut server_row = summary("server-row", "Server row");
        server_row.project_id = Some("alpha".into());
        let mut cached_row = summary("cached-row", "Cached row");
        cached_row.project_id = Some("alpha".into());
        cached_row.cached = true;
        core.inner
            .state
            .lock()
            .sessions
            .extend([server_row, cached_row]);
        assert!(
            core.project_sessions("alpha".into()).is_empty(),
            "without a live endpoint, directory rows cannot authorize fan-out"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_claims_are_the_only_project_authority() {
        let mut sessions = vec![summary("legacy", "Legacy"), summary("tagged", "Tagged")];
        sessions[0].project_id = Some("beta".into());
        let claims = HashMap::from([("tagged".to_string(), "alpha".to_string())]);
        crate::session::apply_project_claims(&mut sessions, &claims);
        assert_eq!(sessions[0].project_id, None);
        assert_eq!(sessions[1].project_id.as_deref(), Some("alpha"));
    }

}
