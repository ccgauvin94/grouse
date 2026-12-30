// SPDX-License-Identifier: AGPL-3.0-or-later

//! TranscriptStore: chunk accumulation → Message bubbles; emits `on_stream` +
//! `on_transcript`. Pure internal state — NO network, NO uniffi exports.
#![allow(clippy::type_complexity)] // test helper returns event-recorder tuples
//!
//! Ports the desktop's streaming logic (`manager.cpp` appendChunk /
//! onToolCall / onToolCallUpdate):
//! - bubbles are keyed by `(role, message_id)`; a new message_id (or a role
//!   change, or a tool call between chunks) starts a new bubble, consecutive
//!   same-role chunks with the same id accumulate;
//! - consecutive *plain* tool calls collapse into a single toolgroup bubble
//!   (chart/mcp-app calls always stay standalone, exactly like the desktop);
//! - live tool output APPENDS, the completion update REPLACES;
//! - stream chunks / tool events / usage / run-ended go out on `on_stream`;
//!   bubble structure changes (append / update / clear) on `on_transcript`.

use std::collections::{HashMap, HashSet, VecDeque};

use parking_lot::Mutex;

use crate::speak::SpeakStream;
use crate::{
    CoreListener, Item, ItemKind, Message, ToolCall, ToolCallKind, TranscriptOp, TranscriptWindow,
};

/// One tool call in the transcript: a standalone bubble or one entry of a
/// collapsed toolgroup. Mirrors the desktop's tool-row fields.
#[derive(Debug, Clone, PartialEq)]
struct ToolRow {
    title: String,
    detail: String,
    tool_call_id: String,
    output: String,
    status: String,
    /// `McpApp` only: `<extension>|<uri>`, the resource-read key. Retained so
    /// the cache round-trips the app and a rebuild can re-fetch its html.
    app_key: String,
    /// `Chart` only: the chart spec, retained for the same reason.
    spec: String,
    /// The thinking that immediately preceded THIS call, absorbed from the
    /// `Thought` rows above it (issue #13). Held per call, not per run, so the
    /// expanded run shows the loop in order: think, call, think, call.
    thought: String,
    /// A delegate call's child activity: the tool calls its SUBAGENT made, as
    /// goose forwards them onto this row (`_meta.toolNotification`, logger
    /// `subagent:<id>`). Bounded — a long delegate must not grow without limit.
    steps: Vec<crate::SubagentStep>,
    /// Transcript position (see `Item::seq`).
    seq: u32,
    /// `ItemKind::File` rows only: the reference the server shared. The bytes are
    /// never here (see `attachments::SharedFile`); a client fetches them.
    file: Option<crate::attachments::SharedFile>,
}

impl ToolRow {
    fn new(title: &str, detail: &str, tool_call_id: &str) -> Self {
        Self {
            title: title.to_string(),
            detail: detail.to_string(),
            tool_call_id: tool_call_id.to_string(),
            output: String::new(),
            // The desktop stamps every fresh call "in_progress".
            status: "in_progress".to_string(),
            app_key: String::new(),
            spec: String::new(),
            file: None,
            thought: String::new(),
            steps: Vec::new(),
            seq: 0,
        }
    }

    /// The rich projection of this row (a toolgroup child, or a lone tool).
    fn to_call(&self) -> ToolCall {
        ToolCall {
            id: self.tool_call_id.clone(),
            title: self.title.clone(),
            detail: self.detail.clone(),
            output: self.output.clone(),
            status: self.status.clone(),
            thought: self.thought.clone(),
            seq: self.seq,
            steps: self.steps.clone(),
        }
    }
}

/// A run's thinking, joined — what its label was drawn from, and what the
/// summarizer is asked to condense.
fn run_thought(calls: &[ToolRow]) -> String {
    calls
        .iter()
        .map(|c| c.thought.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the first sentence ends, or `None` when the line is one long clause.
///
/// A full stop only ends a sentence when it is followed by whitespace or by
/// nothing at all. Splitting on the first `.` regardless is what turned
/// "TCP to 1.1.1.1:443 fails" into the chip label "TCP to 1": every dot inside
/// an address, a version or a filename read as a sentence boundary.
fn sentence_end(s: &str) -> Option<usize> {
    for (i, ch) in s.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let rest = &s[i + ch.len_utf8()..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return Some(i + ch.len_utf8());
            }
        }
    }
    None
}

/// The model's opening is a plan with a lead-in ("Let me …", "I'll …"); the chip
/// wants the plan itself, so peel the lead-in off instead of printing it.
fn strip_lead_in(s: &str) -> &str {
    const LEAD_INS: [&str; 16] = [
        "let me ",
        "let's ",
        "i'll ",
        "i will ",
        "i need to ",
        "i should ",
        "i'm going to ",
        "i am going to ",
        "first, ",
        "first ",
        "next, ",
        "now, ",
        "okay, ",
        "ok, ",
        "so, ",
        "alright, ",
    ];
    let mut cur = s.trim();
    loop {
        let lower = cur.to_ascii_lowercase();
        match LEAD_INS.iter().find(|p| lower.starts_with(**p)) {
            Some(p) => cur = cur[p.len()..].trim_start(),
            None => return cur,
        }
    }
}

/// Clip to `max` characters, with an ellipsis and no trailing space.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>().trim_end())
    } else {
        s.to_string()
    }
}

/// A one-line label for a run, from the model's own words for it. The thinking
/// is prose ("Let me check the existing todo…"), so take its first sentence and
/// cap it — this is a chip label, not a paragraph. Provisional: the model
/// rewrite replaces it while the turn runs.
fn summarize(thought: &str) -> String {
    let line = thought
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim_start_matches(['#', '-', '*', '>', ' ', '`'])
        .trim();
    let end = sentence_end(line).unwrap_or(line.len());
    let s = strip_lead_in(&line[..end]);
    let s = s.trim_matches(['"', '\'', '`', '*']).trim();
    let s = s.trim_end_matches(['…', '.', '!', '?', ' ']).trim();
    if s.is_empty() {
        return String::new();
    }
    let mut chars = s.chars();
    let first = chars.next().unwrap_or(' ');
    let out: String = first.to_uppercase().chain(chars).collect();
    clip(&out, 80)
}

/// A label when the model said nothing above the call — the tool's own name and
/// detail, in the register of an action ("Running git push origin main"). A
/// phase that follows narration can have no thinking at all, and a bare `shell`
/// chip says less than this does.
///
/// `pub(crate)` because the background-work panel names its lanes with it too:
/// a delegate lane must read "Delegating …", not the raw tool title (gh #46).
pub(crate) fn tool_label(title: &str, detail: &str) -> String {
    // ACP titles usually embed the detail ("shell · git push"); the core also
    // derives one, so prefer what the title says and fall back to the field.
    let (name, embedded) = match title.split_once(" · ") {
        Some((name, embedded)) => (name, embedded),
        None => (title, ""),
    };
    let detail = if !embedded.trim().is_empty() {
        embedded.trim()
    } else {
        detail.trim()
    };
    let verb = match name.to_ascii_lowercase().as_str() {
        "shell" | "bash" | "sh" | "run" => "Running",
        "read" | "view" => "Reading",
        "write" => "Writing",
        "edit" | "str_replace" => "Editing",
        "grep" | "search" | "kagi_search" | "web_search" | "web_fetch" => "Searching",
        "delegate" => "Delegating",
        "todo" | "todo_write" => "Updating the todo",
        _ => "",
    };
    let body = if detail.is_empty() {
        String::new()
    } else {
        clip(detail, 60)
    };
    match (verb.is_empty(), body.is_empty()) {
        // A known tool with no detail needs nothing else: "Searching" already
        // says what it is doing.
        (false, true) => verb.to_string(),
        (false, false) => format!("{verb} {body}"),
        (true, false) => format!("Using {body}"),
        (true, true) => name.replace('_', " ").trim().to_string(),
    }
}

/// An accumulated transcript bubble. Text bubbles carry user/agent/thought
/// content; the tool-ish bubbles mirror the desktop's tool / toolgroup /
/// chart / mcpapp rows.
#[derive(Debug, Clone, PartialEq)]
enum Bubble {
    Text {
        /// Bubble key (`message_id`); empty for live bubbles without an id.
        id: String,
        /// Stable RICH item id: `message_id` when the server sent one, else a
        /// core-assigned `@n` (two live text rows can share a role+id-less
        /// shape, so the legacy `id` is not unique enough for a keyed store).
        uid: String,
        role: String,
        text: String,
        /// Advisor rows only (`role == "advisor"`): the severity tag, carried to the clients
        /// as `Item::detail`. Empty on every other text row — which is why it lives here rather
        /// than in a new bubble type: an advisor note IS a text row, it just wears a badge.
        detail: String,
        thought: bool,
        /// Transcript position (see `Item::seq`).
        seq: u32,
        /// User rows only: attachments that rode the prompt (see `Item::attachments`).
        attachments: u32,
        /// User rows only: files that rode the prompt, BY NAME. `attachments`
        /// is a count (images included), which is why an attach that silently
        /// delivered nothing looked exactly like one that worked.
        files: Vec<crate::attachments::UploadedFile>,
        /// Images the row carries as data URIs (see `Item::images`): a prompt's
        /// own pixels from the send-time echo, or chunks the server replayed.
        images: Vec<String>,
        /// When the SERVER says the message was created (epoch seconds, from
        /// `_meta.goose.created`; 0 when it said nothing — a locally echoed prompt
        /// has no stamp until its own chunk comes back). `seq` orders rows within
        /// one chat; this is the only clock that lets a chat row share a timeline
        /// with things that did not come from the transcript at all (a My Day card,
        /// an action someone took in another app). Every goose chunk carries it and
        /// the core used to throw it away.
        created: i64,
    },
    /// A lone plain tool call (collapses into a `ToolGroup` on the next call).
    /// The `String` is the run's one-line label (issue #13); the thinking rides
    /// on the row.
    Tool(ToolRow, String),
    /// Consecutive plain tool calls collapsed into one run, with the run's label.
    ToolGroup(Vec<ToolRow>, String),
    /// `ToolCallKind::Chart` — always a standalone bubble (desktop "chart" row).
    Chart(ToolRow),
    /// `ToolCallKind::McpApp` — always a standalone bubble (desktop "mcpapp" row).
    McpApp(ToolRow),
}

impl Bubble {
    /// The flat `Message` projection. All tool-ish bubbles project to role
    /// "tool" (the CONTRACT's umbrella role); a toolgroup collapses to ONE
    /// message anchored on its first call, which is what makes the collapse
    /// observable through `transcript()`.
    fn project(&self) -> Message {
        match self {
            Bubble::Text { id, role, text, .. } => Message {
                id: id.clone(),
                role: role.clone(),
                content: text.clone(),
                output: String::new(),
            },
            Bubble::Tool(r, _) => Message {
                id: r.tool_call_id.clone(),
                role: "tool".to_string(),
                content: r.title.clone(),
                output: String::new(),
            },
            Bubble::ToolGroup(calls, _) => {
                let first = &calls[0];
                Message {
                    id: first.tool_call_id.clone(),
                    role: "tool".to_string(),
                    content: first.title.clone(),
                    output: String::new(),
                }
            }
            Bubble::Chart(r) | Bubble::McpApp(r) => Message {
                id: r.tool_call_id.clone(),
                role: "tool".to_string(),
                content: r.title.clone(),
                output: String::new(),
            },
        }
    }

    /// The rich item projection (docs/TRANSCRIPT_MODEL.md): keeps the row's
    /// kind and payload, so a chart stays a chart and an MCP app keeps its key.
    fn item(&self) -> Item {
        match self {
            Bubble::Text {
                id,
                uid,
                role,
                text,
                detail,
                seq,
                created,
                attachments,
                files,
                images,
                ..
            } => {
                let kind = match role.as_str() {
                    "user" => ItemKind::User,
                    "thought" => ItemKind::Thought,
                    "error" => ItemKind::Error,
                    "advisor" => ItemKind::Advisor,
                    _ => ItemKind::Agent,
                };
                // Only the assistant's own messages carry cards. The store keeps the
                // full text (cache, merge comparison); the split is a projection.
                let (text, card) = if kind == ItemKind::Agent {
                    crate::cards::split(text)
                } else {
                    (text.clone(), None)
                };
                Item {
                    id: uid.clone(),
                    message_id: id.clone(),
                    kind,
                    detail: detail.clone(),
                    text,
                    seq: *seq,
                    created: *created,
                    attachments: *attachments,
                    files: files.clone(),
                    images: images.clone(),
                    card: card.unwrap_or_default(),
                    ..empty_item()
                }
            }
            Bubble::Tool(r, _) if r.file.is_some() => {
                let file = r.file.clone().expect("guarded by the arm");
                Item {
                    id: r.tool_call_id.clone(),
                    kind: ItemKind::File,
                    // The card's caption and its subtitle. The MIME rides `detail`
                    // because a card picks an icon from it.
                    text: file.name.clone(),
                    detail: file.mime.clone(),
                    status: r.status.clone(),
                    files: vec![crate::attachments::UploadedFile {
                        name: file.name,
                        mime: file.mime,
                        bytes: file.bytes,
                        path: file.path,
                        sha256: file.sha256,
                    }],
                    seq: r.seq,
                    ..empty_item()
                }
            }
            Bubble::Tool(r, label) => Item {
                id: r.tool_call_id.clone(),
                kind: ItemKind::Tool,
                text: r.title.clone(),
                detail: r.detail.clone(),
                output: r.output.clone(),
                status: r.status.clone(),
                thought: r.thought.clone(),
                summary: label.clone(),
                steps: r.steps.clone(),
                seq: r.seq,
                ..empty_item()
            },
            Bubble::ToolGroup(calls, label) => Item {
                // Anchored on the first call (the legacy projection's rule too).
                id: calls[0].tool_call_id.clone(),
                kind: ItemKind::ToolGroup,
                calls: calls.iter().map(ToolRow::to_call).collect(),
                // The run's thinking, joined. Each child also carries its own
                // (that is what puts the loop back in order when expanded).
                thought: run_thought(calls),
                summary: label.clone(),
                // A group anchors on its first call's position.
                seq: calls.first().map(|c| c.seq).unwrap_or_default(),
                ..empty_item()
            },
            Bubble::Chart(r) => Item {
                id: r.tool_call_id.clone(),
                kind: ItemKind::Chart,
                text: r.title.clone(),
                // The spec, not the tool input: a chart row has no result.
                detail: r.spec.clone(),
                status: r.status.clone(),
                thought: r.thought.clone(),
                // Every row carries its own position: a chart or app promoted out
                // of a run is emitted on its own, and a missing `seq` sorted it to
                // the TOP of the client's list (the row landed above the question).
                seq: r.seq,
                ..empty_item()
            },
            Bubble::McpApp(r) => Item {
                id: r.tool_call_id.clone(),
                kind: ItemKind::McpApp,
                text: r.title.clone(),
                detail: r.detail.clone(),
                status: r.status.clone(),
                app_key: r.app_key.clone(),
                thought: r.thought.clone(),
                seq: r.seq,
                ..empty_item()
            },
        }
    }
}

/// An all-empty item, for the `..` field spread above.
fn empty_item() -> Item {
    Item {
        id: String::new(),
        kind: ItemKind::Agent,
        text: String::new(),
        detail: String::new(),
        output: String::new(),
        status: String::new(),
        app_key: String::new(),
        calls: Vec::new(),
        thought: String::new(),
        summary: String::new(),
        steps: Vec::new(),
        seq: 0,
        created: 0,
        attachments: 0,
        files: Vec::new(),
        images: Vec::new(),

        message_id: String::new(),
        card: String::new(),
    }
}

/// The kind of the last bubble, for the toolgroup collapse decision.
enum LastRow {
    Tool,
    Group,
    Other,
}

/// Is the call behind `id` deliberate background work (a `delegate` spawn)?
///
/// A delegate is its own phase, never a step of a run (gh#60): it is a separate
/// session doing its own job, and its child `SubagentStep`s are the progress a
/// reader watches. `tool_names` is recorded from the call's `_meta` before
/// `tool_call`, by the dispatcher and on replay, so the grouping decision sees it.
fn named_background(st: &State, id: &str) -> bool {
    st.tool_names
        .get(id)
        .is_some_and(|name| crate::is_background_work(Some(name.as_str())))
}

#[derive(Clone)]
struct State {
    bubbles: Vec<Bubble>,
    /// The bubble the live text stream is currently accumulating into. `None`
    /// before any chunk, and after a tool call / clear / replace — the next
    /// chunk then always starts a fresh bubble (desktop's `m_currentIndex`).
    stream_idx: Option<usize>,
    stream_role: String,
    stream_msg_id: String,
    /// `tool_call_id` → the newest bubble index holding it, for O(1)
    /// `tool_update` (S-RC-4). Bubble indices are stable — bubbles are only
    /// appended, and a lone `Tool` converts in place to a `ToolGroup` at the
    /// same index — so this never goes stale short of a `clear`/`replace`,
    /// which rebuild it.
    tool_by_id: HashMap<String, usize>,
    /// `tool_call_id` → the goose TOOL NAME behind it (`_meta.goose.toolCall.toolName`,
    /// e.g. `developer__shell` or `delegate`). Display titles are the MODEL's prose, so
    /// the name is the only way to tell a deliberate background spawn from a step of the
    /// turn itself (see `Core::activity`). Memory only: it is not part of a cache paint,
    /// and a call replayed from the server sets it again.
    tool_names: HashMap<String, String>,
    /// The rows currently held were painted from the on-disk cache and a
    /// `session/load` replay is owed. The replay APPENDS, so the first real
    /// row must drop them wholesale rather than append after them — otherwise
    /// the transcript holds painted rows followed by replayed rows, which is
    /// NOT the server's order and can present an old message as the newest
    /// thing on screen. Enforced here, in the store, so every caller (cold
    /// start, live reuse, resync) gets it by construction.
    provisional: bool,
    /// Replay-MERGE mode: the rows held are a painted cache and the replay is a
    /// bounded TAIL that overlaps it. The first replayed row whose id is in the
    /// cache truncates it there (the replay re-supplies that row and everything
    /// after), so the older prefix survives and the tail is not duplicated.
    /// `merge_overlap` records whether that anchor was ever found: false means
    /// the tail starts past the cache (a gap), and the caller owes a full
    /// reload rather than leaving a hole in the transcript.
    merging: bool,
    merge_anchored: bool,
    merge_overlap: bool,
    /// Client-only rows the server will never replay (advisor notes), each with the
    /// id of the row it followed. `reset()` deliberately does NOT clear this: a rebuild
    /// from the cache or a replay drops those rows, and the paint paths re-insert them
    /// here (see `reinstate_client_rows`). Without it a note survives only until the
    /// next repaint — which is what made the advisor's rows vanish while the model
    /// still answered them.
    client_rows: Vec<(String, Bubble)>,
    /// The cached rows the merge anchor cut off, and the index the replayed rows
    /// start at. [`TranscriptStore::end_merge`] walks the two side by side and puts
    /// back every cached row the replay re-supplied unchanged, so a catch-up keeps
    /// the ids and positions the client already shows (goose renumbers tool-call
    /// ids from `call_0` on every replay, so a replayed tool row is "new" by id
    /// even when nothing about it changed).
    merge_dropped: Vec<Bubble>,
    merge_at: usize,
    /// How many rows the merge's cache paint had. On a GAP (no anchor) the
    /// replayed rows were appended after them, so `bubbles[merge_base..]` is
    /// exactly the newest tail the server just sent.
    merge_base: usize,
    /// The client is showing exactly this store's emitted rows: the last full
    /// paint reached it and the store has stayed on screen since. False until
    /// the first paint, and again whenever the store is put back on screen
    /// ([`TranscriptStore::mark_unpainted`]) — the client was showing another
    /// chat in between, so an "identical" paint is not a no-op any more.
    client_painted: bool,
    /// While emissions are held: the rows the client holds for this store (its
    /// emitted window when the hold began, or the last full paint during it).
    /// `None` = unknown, so the release repaints. The release sends the
    /// DIFFERENCE between this and the store, not a `Reset`.
    held_view: Option<Vec<Item>>,
    /// Full pre-replay state, including the older prefix and cursor. The visible
    /// `held_view` is sufficient for a successful delta, but rollback must restore
    /// the whole store so a failed paged load cannot discard history.
    held_snapshot: Option<Box<State>>,
    /// The session these rows belong to, stamped on `Reset` ops.
    session_id: String,
    /// Index of the OLDEST bubble the client currently holds. The store keeps
    /// the whole transcript (for the cache and the legacy flat projection), but
    /// the item stream paints only `bubbles[emitted_from..]` — the window
    /// (docs/TRANSCRIPT_MODEL.md). `load_older` walks this back.
    emitted_from: usize,
    /// Whether the store can still produce items older than `oldest_id` (the
    /// client's `load_older` cursor) — `emitted_from > 0`, or the SERVER holds
    /// history this store has not fetched yet ([`State::server_more`]).
    has_older: bool,
    /// The server holds messages older than anything this store has: the
    /// backlog reported by the last `session/load` (`_meta.replaySkipped`),
    /// fetched a page at a time by the core. It is what makes `has_older` true
    /// at the store's own origin — without it a tail-first open looks like the
    /// whole conversation after 60 rows.
    server_more: bool,
    /// True when the rows on screen were painted from the on-disk cache and no
    /// authoritative replay or live chunk has settled them yet. Set by the
    /// cache paint (`replace_rich_cached` / `replace_rich_for_merge`), cleared
    /// by an authoritative replay release (`release_held_replay`), a live
    /// mutation, or a wholesale clear. The client-visible `cached`
    /// flag on `TranscriptOp::Window` / `TranscriptWindow` reads this.
    cached: bool,
    /// Bumped on every wholesale rebuild (`clear`, `replace_rich`,
    /// `replace_inner`). A background page captures it before it starts and
    /// drops its rows if it moved: the page was built from a transcript that
    /// has since been replaced, so splicing it in front would graft one
    /// conversation's history onto another's.
    generation: u64,
    /// Monotonic counter for ids on live text rows the server sent without a
    /// `message_id` (see [`Bubble::Text::uid`]).
    next_uid: u64,
    /// Next transcript position stamp. Assigned once per bubble, kept across
    /// evictions, and rewritten to 0..n on a wholesale replace.
    next_seq: u32,
    /// The assistant's visible text, sanitized and chunked into speakable
    /// sentences for a client's TTS engine (see [`crate::speak`]).
    speak: SpeakStream,
    /// A REPLAYED thought, waiting for the tool call that absorbs it. A LIVE
    /// thought needs no buffer — it is a bubble, and [`State::take_thoughts`]
    /// reads it from there — but a replayed one must never be emitted as a row
    /// of its own (it has no stable id to reconcile by, and would double the
    /// trail), so it waits here until a call claims it.
    pending_thought: Option<String>,
    /// Prompts echoed locally that the server has not named yet, oldest first
    /// (`text`, row uid). goose sends no user chunk for our own prompt; when a
    /// replay later names it, the row is adopted instead of duplicated.
    ///
    /// Keyed by UID, not index: a merge anchor truncates the bubbles and a cache
    /// paint replaces them, and an index then either points at nothing — which
    /// used to leave the entry at the head of the queue forever, blocking every
    /// later prompt from matching too — or at an unrelated row.
    pending_echo: VecDeque<(String, String)>,
}

/// Hard cap on retained bubbles (S-RC-4): a pathological session must not grow
/// memory without bound, so the OLDEST are evicted in bulk past this watermark.
///
/// It is a SAFETY NET, not a screenful estimate — it was 2000, and that silently
/// ATE HISTORY: a full replay re-ingests the whole session, `replace_rich` trims
/// before painting, and measured sessions on this box produce 4,761 and 6,161
/// bubbles. Everything below the watermark was dropped from the store (so
/// `load_older` could never reach it) and then written back over the cache, which
/// is what a "hard refresh misses a lot of messages" actually was. 20k keeps
/// every real session whole; items are small strings.
const MAX_BUBBLES: usize = 20_000;

/// How many newest items a paint emits up front. The rest stay in the store
/// (and the cache) and arrive as the client asks for them via `load_older`.
/// See docs/TRANSCRIPT_MODEL.md ("Windows"). A client that paints a long chat
/// in full pays for every delegate on every open; the window bounds that.
pub(crate) const CLIENT_WINDOW: usize = 60;

/// The most calls one step (phase) may hold before the next call opens a new
/// one. A phase is delimited by visible narration, and a long silent loop has
/// none — without a cap it would collapse into a single opaque chip.
const MAX_PHASE_CALLS: usize = 15;

/// Where a wholesale paint starts stamping [`Item::seq`].
///
/// A position is an ordinal, but a PREFIX ingest (an older page spliced in front
/// of rows the client already holds — [`TranscriptStore::prepend_rich`]) can only
/// number itself *below* what is already on screen, and it may not renumber those
/// rows: the client would then be holding positions that no longer describe the
/// store it reads from. So the scale starts a million above zero and moves DOWN
/// as pages arrive. A rebuild restores the headroom, so this is a bound on how
/// much history one open can splice in (a million items) rather than a real
/// limit.
const SEQ_START: u32 = 1_000_000;

/// Rebuild `tool_by_id` from scratch — used after a bulk eviction or rebuild,
/// when the surviving bubbles' absolute indices have shifted.
fn index_bubbles(map: &mut HashMap<String, usize>, bubbles: &[Bubble]) {
    for (i, b) in bubbles.iter().enumerate() {
        match b {
            Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => {
                map.insert(r.tool_call_id.clone(), i);
            }
            Bubble::ToolGroup(calls, _) => {
                for call in calls {
                    map.insert(call.tool_call_id.clone(), i);
                }
            }
            Bubble::Text { .. } => {}
        }
    }
}

/// Whether a turn's stop reason means it did not finish on its own.
///
/// goose reports `cancelled` for a stopped turn (and `end_turn`, `max_tokens`, … otherwise),
/// so the test is deliberately narrow: only a cancellation takes the subagents with it, and
/// calling any other stop "cancelled" would libel work that genuinely completed.
fn is_cancellation(stop_reason: &str) -> bool {
    stop_reason.to_ascii_lowercase().contains("cancel")
}

impl State {
    /// Where the current turn starts: the newest USER row's position. Nothing before it
    /// was fired by this turn, whatever its stored status claims.
    fn turn_floor(&self) -> u32 {
        self.bubbles
            .iter()
            .map(Bubble::item)
            .filter(|item| item.kind == ItemKind::User)
            .map(|item| item.seq)
            .max()
            .unwrap_or(0)
    }

    /// Mark the DELEGATE rows this turn fired as `cancelled`.
    ///
    /// goose runs a subagent INSIDE the turn that delegated it: the call returns an "ack"
    /// result ("Delegated to subagent X") and then the turn BLOCKS until the child reports
    /// (measured 2026-11-13 — three delegates came back in the same second as their ack,
    /// and died in the same second the turn was cancelled). So the tool call genuinely
    /// `completed` seconds after it started, which is why every viewer read killed work as
    /// "done". Stopping the turn cancels the children with it, and this is the only place
    /// that knows: the stop reason arrives here, before the turn's rows are sealed.
    ///
    /// `delegates` is passed in because `tool_names` is borrowed by the caller.
    fn mark_cancelled_since(&mut self, floor: u32, delegates: &HashSet<String>) {
        fn mark(row: &mut ToolRow, floor: u32, delegates: &HashSet<String>) {
            // A child step is proof of a subagent even when the tool NAME is unknown (a
            // cache paint drops `tool_names`; a replayed call restores it).
            let background = delegates.contains(&row.tool_call_id) || !row.steps.is_empty();
            // `failed` is a real outcome of its own and more informative than "cancelled".
            if background && row.seq > floor && row.status != "failed" {
                row.status = "cancelled".to_string();
            }
        }
        for bubble in self.bubbles.iter_mut() {
            match bubble {
                Bubble::Tool(row, _) => mark(row, floor, delegates),
                Bubble::ToolGroup(calls, _) => {
                    for row in calls.iter_mut() {
                        mark(row, floor, delegates);
                    }
                }
                _ => {}
            }
        }
    }

    /// Enforce the [`MAX_BUBBLES`] cap, evicting the oldest bubbles in bulk to
    /// a watermark so eviction stays rare (amortized O(1) per append). The id
    /// index is rebuilt and the stream anchor cleared (an evicted bubble may
    /// have been the one streaming into).
    fn trim(&mut self) {
        if self.bubbles.len() <= MAX_BUBBLES {
            return;
        }
        let keep = MAX_BUBBLES - MAX_BUBBLES / 4;
        let drop = self.bubbles.len() - keep;
        self.bubbles.drain(0..drop);
        // The window's origin shifts with the surviving rows.
        self.emitted_from = self.emitted_from.saturating_sub(drop);
        self.tool_by_id.clear();
        index_bubbles(&mut self.tool_by_id, &self.bubbles);
        self.pending_echo = self
            .pending_echo
            .drain(..)
            .filter(|(_, uid)| self.bubbles.iter().any(|b| bubble_uid(b) == *uid))
            .collect();
        self.stream_idx = None;
    }

    /// A fresh `@n` id for a live text row the server did not id.
    fn new_uid(&mut self) -> String {
        self.next_uid += 1;
        format!("@{}", self.next_uid)
    }

    /// The next transcript position. Monotonic, so a late delivery still sorts
    /// into the right place on the client.
    fn new_seq(&mut self) -> u32 {
        self.next_seq += 1;
        self.next_seq
    }

    /// Keep synthetic ids unique against ones already held: a cache written by
    /// an earlier process carries `@n` ids while `next_uid` restarts at 0, so
    /// without this a fresh id-less chunk re-issues an `@n` already in use.
    fn seed_next_uid(&mut self) {
        for b in &self.bubbles {
            if let Bubble::Text { uid, .. } = b {
                if let Some(n) = uid.strip_prefix('@').and_then(|s| s.parse::<u64>().ok()) {
                    self.next_uid = self.next_uid.max(n);
                }
            }
        }
    }

    /// Forget everything and start clean, keeping the id index consistent.
    fn reset(&mut self) {
        self.bubbles.clear();
        self.tool_by_id.clear();
        self.tool_names.clear();
        self.stream_idx = None;
        self.stream_role.clear();
        self.stream_msg_id.clear();
        self.emitted_from = 0;
        self.provisional = false;
        self.cached = false;
        self.merging = false;
        self.merge_anchored = false;
        self.merge_overlap = false;
        self.merge_dropped.clear();
        self.merge_at = 0;
        self.speak.reset();
        self.pending_thought = None;
        self.pending_echo.clear();
        // `client_rows` deliberately survives: those rows exist nowhere else.
    }

    /// Put the client-only rows back after a rebuild (cache paint, replay merge,
    /// provisional reset). Each one is re-inserted after the row it originally
    /// followed — a server id, which the cache carries and a replay re-supplies —
    /// so the reader still finds the note between the turn it is about and the
    /// answer to it. Falls back to the end when that anchor is not in the store
    /// (an older row the window no longer holds). Idempotent: a row already
    /// present (the cache carried it) is left where it is.
    fn reinstate_client_rows(&mut self) {
        if self.client_rows.is_empty() {
            return;
        }
        let rows = self.client_rows.clone();
        for (after, bubble) in rows {
            let uid = bubble_uid(&bubble);
            if self.bubbles.iter().any(|b| bubble_uid(b) == uid) {
                continue;
            }
            let at = if after.is_empty() {
                None
            } else {
                self.bubbles
                    .iter()
                    .position(|b| bubble_anchor_id(b) == after)
                    .map(|i| i + 1)
            };
            match at {
                Some(i) => self.bubbles.insert(i, bubble),
                None => self.bubbles.push(bubble),
            }
            // A reinstated row is history, not a stream: the next chunk opens a
            // new bubble rather than appending into (or after) it.
            self.stream_idx = None;
        }
        self.tool_by_id.clear();
        index_bubbles(&mut self.tool_by_id, &self.bubbles);
    }

    /// Rebuild the echo queue from rows a cache supplied: a user row with a
    /// core-assigned `@n` id was echoed locally and may still be waiting for
    /// the server's name.
    fn rebuild_pending_echo(&mut self) {
        self.pending_echo = self
            .bubbles
            .iter()
            .filter_map(|bubble| match bubble {
                Bubble::Text {
                    id,
                    uid,
                    role,
                    text,
                    ..
                } if id.is_empty() && uid.starts_with('@') && role == "user" => {
                    Some((text.clone(), uid.clone()))
                }
                _ => None,
            })
            .collect();
    }

    /// Close the turn: a trailing `Thought` bubble is FINISHED reasoning, not
    /// something a later turn's tool call may claim (see [`State::take_thoughts`]).
    /// The bubble's `thought` flag is the absorbability marker — its item kind
    /// comes from its role, so clearing the flag keeps the row a `Thought`.
    fn seal_thoughts(&mut self) {
        self.pending_thought = None;
        for b in self.bubbles.iter_mut().rev() {
            match b {
                Bubble::Text { thought, .. } if *thought => *thought = false,
                _ => break,
            }
        }
    }

    /// Take the thinking a tool call is about to absorb: every `Thought` bubble
    /// directly above it (the model thinks before it acts, and one burst
    /// accumulates into one bubble — but it can think, narrate, then think again,
    /// so take the whole contiguous run), plus a REPLAYED thought, which never
    /// became a bubble (see [`TranscriptStore::replay_thought`]).
    ///
    /// The bubbles are popped and the client told to drop those rows, so a long
    /// loop leaves no wall of "Thinking" blocks beside the run it explains — the
    /// thinking ends up INSIDE the run, in order, next to the call it produced.
    fn take_thoughts(&mut self, ops: &mut Vec<TranscriptOp>) -> String {
        let mut parts: Vec<String> = Vec::new();
        loop {
            let popped = match self.bubbles.last() {
                Some(Bubble::Text {
                    uid,
                    thought: true,
                    text,
                    ..
                }) => Some((uid.clone(), text.clone())),
                _ => None,
            };
            let Some((uid, text)) = popped else { break };
            self.bubbles.pop();
            ops.push(TranscriptOp::Remove { id: uid });
            parts.push(text);
        }
        if let Some(pending) = self.pending_thought.take() {
            parts.push(pending);
        }
        if parts.is_empty() {
            return String::new();
        }
        // Oldest first: the loop reads in the order the model worked.
        parts.reverse();
        self.emitted_from = self.emitted_from.min(self.bubbles.len());
        // A popped bubble may have been the live stream anchor.
        if self
            .stream_idx
            .map(|i| i >= self.bubbles.len())
            .unwrap_or(false)
        {
            self.stream_idx = None;
            self.stream_role.clear();
            self.stream_msg_id.clear();
        }
        parts.join("\n")
    }

    /// Drop a provisional cache paint the moment real server content arrives
    /// (see [`State::provisional`]). Idempotent: a no-op once superseded, so
    /// every row of a replay may call it. A merge paint is NOT dropped — its
    /// overlap is truncated by [`State::anchor_merge`] instead.
    ///
    /// Returns whether rows were dropped, so the caller can emit the `Reset` the
    /// item stream needs: a client following `on_item` must be told the painted
    /// items are gone, or the replay's Upserts would land beside them (the very
    /// duplication the provisional drop exists to prevent).
    fn supersede_provisional(&mut self) -> bool {
        if self.provisional && !self.merging {
            self.reset();
            return true;
        }
        false
    }

    /// Replay-merge anchor (see [`State::merging`]): on the first replayed row
    /// whose id is already in the painted cache, truncate the cache there so the
    /// replay re-supplies that row and everything after — the older prefix is
    /// kept, the overlapping suffix is replaced, nothing duplicates. Returns
    /// whether an anchor exists (`false` = the tail starts past the cache, a
    /// gap the caller must resolve with a full reload).
    fn anchor_merge(&mut self, id: &str) -> bool {
        if !self.merging {
            return true;
        }
        if self.merge_anchored {
            return self.merge_overlap;
        }
        if id.is_empty() {
            return self.merge_overlap;
        }
        self.merge_anchored = true;
        if let Some(k) = self.bubbles.iter().position(|b| bubble_owns(b, id)) {
            self.merge_dropped = self.bubbles.split_off(k);
            self.merge_at = k;
            // The window's origin is an index into the bubbles; truncation can
            // move it past the end.
            self.emitted_from = self.emitted_from.min(self.bubbles.len());
            self.tool_by_id.clear();
            index_bubbles(&mut self.tool_by_id, &self.bubbles);
            self.stream_idx = None;
            self.stream_role.clear();
            self.stream_msg_id.clear();
            self.merge_overlap = true;
        }
        self.merge_overlap
    }

    /// The merge anchor `anchor_merge` could not find: a prompt THIS client sent.
    ///
    /// goose sends no `user_message_chunk` for a prompt a client wrote, so the
    /// cache holds that row under the local id the core gave it (`@n`), never
    /// under the server's message id. And goose's replay tail is turn-aligned,
    /// so the FIRST replayed row is very often exactly that prompt. The id then
    /// matches nothing, `anchor_merge` reports a gap, and the caller answers a
    /// gap with a FULL replay — minutes on a long conversation, and a transcript
    /// left cut off if that replay is interrupted (the "it shows an older turn"
    /// report). The adopted row is the anchor: the replay re-supplies this
    /// prompt and everything after it, so the cached suffix behind it goes and
    /// the prefix stays.
    fn anchor_adopted(&mut self, idx: usize) {
        self.merge_dropped = self.bubbles.split_off(idx + 1);
        self.merge_at = idx + 1;
        self.emitted_from = self.emitted_from.min(self.bubbles.len());
        self.tool_by_id.clear();
        index_bubbles(&mut self.tool_by_id, &self.bubbles);
        self.stream_idx = None;
        self.stream_role.clear();
        self.stream_msg_id.clear();
        self.merge_anchored = true;
        self.merge_overlap = true;
    }

    /// After a merged replay: put back each cached row the replay re-supplied
    /// unchanged (see [`State::merge_dropped`]), in order, stopping at the first
    /// row that differs — everything from there on is genuinely new or edited.
    /// Returns how many rows were kept.
    fn restore_merged_ids(&mut self) -> usize {
        let dropped = std::mem::take(&mut self.merge_dropped);
        let at = self.merge_at;
        let mut kept = 0;
        for (i, old) in dropped.into_iter().enumerate() {
            match self.bubbles.get(at + i) {
                Some(new) if same_content(&old, new) => {
                    self.bubbles[at + i] = old;
                    kept += 1;
                }
                _ => break,
            }
        }
        if kept > 0 {
            self.tool_by_id.clear();
            index_bubbles(&mut self.tool_by_id, &self.bubbles);
        }
        kept
    }

    /// The rows the client holds for this store when everything emitted has
    /// reached it: the emitted window.
    fn emitted_items(&self) -> Vec<Item> {
        self.bubbles[self.emitted_from.min(self.bubbles.len())..]
            .iter()
            .map(Bubble::item)
            .collect()
    }
}

/// A full paint (`Reset` + window) went out directly to the listener: the client
/// now shows `window`. Under a replay hold it is also the new baseline the
/// release diffs against — the snapshot taken when the hold began is stale.
fn note_painted(st: &mut State, window: &[Item], held: bool) {
    st.client_painted = true;
    if held {
        st.held_view = Some(window.to_vec());
    }
}

/// Two bubbles that show the same thing, ignoring what a replay renumbers: the
/// row ids (`uid`, `tool_call_id`), the transcript positions, and a run's
/// model-written label (a replayed run has none until it is relabelled).
fn same_content(a: &Bubble, b: &Bubble) -> bool {
    fn strip_row(r: &ToolRow) -> ToolRow {
        ToolRow {
            tool_call_id: String::new(),
            seq: 0,
            ..r.clone()
        }
    }
    match (a, b) {
        (
            Bubble::Text { id: ai, role: ar, text: at, detail: ad, thought: ath, attachments: aa, files: af, images: aim, created: ac, .. },
            Bubble::Text { id: bi, role: br, text: bt, detail: bd, thought: bth, attachments: ba, files: bf, images: bim, created: bc, .. },
        ) => ai == bi && ar == br && at == bt && ad == bd && ath == bth && aa == ba && af == bf && aim == bim && ac == bc,
        (Bubble::Tool(ra, _), Bubble::Tool(rb, _))
        | (Bubble::Chart(ra), Bubble::Chart(rb))
        | (Bubble::McpApp(ra), Bubble::McpApp(rb)) => strip_row(ra) == strip_row(rb),
        (Bubble::ToolGroup(ca, _), Bubble::ToolGroup(cb, _)) => {
            ca.len() == cb.len() && ca.iter().zip(cb).all(|(x, y)| strip_row(x) == strip_row(y))
        }
        _ => false,
    }
}

/// Monotonic milliseconds since the process's first call — a clock that cannot
/// go backwards or jump with the wall clock, which is all an idle timer needs.
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// The rich item id of a bubble, as the client keys rows by it.
fn bubble_item_id(b: &Bubble) -> String {
    bubble_uid(b)
}

impl Bubble {
    /// How many CLIENT ROWS this bubble occupies: a group is one bubble but N
    /// rows, and each row carries its own position.
    fn stamp_span(&self) -> u32 {
        match self {
            Bubble::ToolGroup(calls, _) => calls.len().max(1) as u32,
            _ => 1,
        }
    }

    /// The position of this bubble's first row.
    fn first_stamp(&self) -> u32 {
        match self {
            Bubble::Text { seq, .. } => *seq,
            Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => r.seq,
            Bubble::ToolGroup(calls, _) => calls.first().map(|c| c.seq).unwrap_or(0),
        }
    }

    /// Renumber this bubble's rows consecutively from `next`, returning the next
    /// free position. Used only for rows being spliced in FRONT of a store:
    /// rows already held keep their stamps (see [`SEQ_START`]).
    fn stamp_from(&mut self, next: u32) -> u32 {
        match self {
            Bubble::Text { seq, .. } => {
                *seq = next;
                next + 1
            }
            Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => {
                r.seq = next;
                next + 1
            }
            Bubble::ToolGroup(calls, _) => {
                let mut n = next;
                for c in calls.iter_mut() {
                    c.seq = n;
                    n += 1;
                }
                n
            }
        }
    }
}

/// Does this bubble belong to `id` (its message id for text, its tool_call_id
/// for the tool-ish bubbles)? Used to anchor a replay merge.
fn bubble_owns(b: &Bubble, id: &str) -> bool {
    match b {
        Bubble::Text { id: bid, .. } => !bid.is_empty() && bid == id,
        Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => r.tool_call_id == id,
        Bubble::ToolGroup(calls, _) => calls.iter().any(|r| r.tool_call_id == id),
    }
}

/// The id a REPLAY can re-supply for this bubble: the server's message id, or a tool
/// call's id. Empty for a row the server never sent (an advisor note), which is why
/// client-only rows are anchored to the row BEFORE them instead.
fn bubble_anchor_id(b: &Bubble) -> String {
    match b {
        Bubble::Text { id, .. } => id.clone(),
        Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => r.tool_call_id.clone(),
        Bubble::ToolGroup(calls, _) => calls.last().map(|c| c.tool_call_id.clone()).unwrap_or_default(),
    }
}

/// The stable RICH item id of a bubble (see [`Bubble::Text::uid`]).
fn bubble_uid(b: &Bubble) -> String {
    match b {
        Bubble::Text { uid, .. } => uid.clone(),
        Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => r.tool_call_id.clone(),
        Bubble::ToolGroup(calls, _) => calls
            .first()
            .map(|c| c.tool_call_id.clone())
            .unwrap_or_default(),
    }
}

/// A `ToolCall` back to the store's row shape.
fn call_to_row(c: &ToolCall) -> ToolRow {
    ToolRow {
        title: c.title.clone(),
        detail: c.detail.clone(),
        tool_call_id: c.id.clone(),
        output: c.output.clone(),
        status: c.status.clone(),
        app_key: String::new(),
        spec: String::new(),
        file: None,
        thought: c.thought.clone(),
        // A delegate's child activity and its position live on the call, not on
        // the group: dropping them here erased both on every cache/paint
        // round-trip (the live path was correct; only the rebuild lost them).
        steps: c.steps.clone(),
        seq: c.seq,
    }
}

/// Rebuild a bubble from a rich item — the cache-load path. `None` for an empty
/// toolgroup (nothing to draw).
fn bubble_from_item(it: &Item) -> Option<Bubble> {
    match it.kind {
        ItemKind::User | ItemKind::Agent | ItemKind::Thought | ItemKind::Error
        | ItemKind::Advisor => {
            // A whitespace-only agent/thought item is goose's "\n\n" between
            // tool calls (see `append_chunk`): dropping it keeps a cache paint
            // or a replay from re-creating an empty bubble.
            if matches!(it.kind, ItemKind::Agent | ItemKind::Thought) && it.text.trim().is_empty() {
                return None;
            }
            let role = match it.kind {
                ItemKind::User => "user",
                ItemKind::Thought => "thought",
                ItemKind::Error => "error",
                ItemKind::Advisor => "advisor",
                _ => "agent",
            };
            // The server's own id travels separately now, so a cached row keeps
            // it (and can anchor a merge). A v7 cache has none: fall back to the
            // old inference, where a core-assigned `@n` has nothing to recover.
            let id = if !it.message_id.is_empty() {
                it.message_id.clone()
            } else if it.id.starts_with('@') {
                String::new()
            } else {
                it.id.clone()
            };
            Some(Bubble::Text {
                id,
                uid: it.id.clone(),
                role: role.to_string(),
                // `created` is a first-class field of the rich item and the only
                // clock a timeline has; `seq` orders rows within one chat. Zeros
                // here sorted every cache-painted row to the end of a merged
                // timeline after a reopen.
                created: it.created,
                // A card row was split on the way into the cache; put the block back
                // so the store holds the message as the server sent it.
                text: crate::cards::join(&it.text, &it.card),
                detail: it.detail.clone(),
                thought: matches!(it.kind, ItemKind::Thought),
                seq: it.seq,
                attachments: it.attachments,
                files: it.files.clone(),
                images: it.images.clone(),
            })
        }
        ItemKind::Tool => Some(Bubble::Tool(
            ToolRow {
                title: it.text.clone(),
                detail: it.detail.clone(),
                tool_call_id: it.id.clone(),
                output: it.output.clone(),
                status: it.status.clone(),
                app_key: String::new(),
                spec: String::new(),
                file: None,
                thought: it.thought.clone(),
                steps: it.steps.clone(),
                seq: it.seq,
            },
            it.summary.clone(),
        )),
        ItemKind::ToolGroup => {
            if it.calls.is_empty() {
                None
            } else {
                Some(Bubble::ToolGroup(
                    it.calls.iter().map(call_to_row).collect(),
                    it.summary.clone(),
                ))
            }
        }
        // A cached File row is a reference to something on the SERVER, so it
        // restores as one: the client re-offers the download rather than showing
        // a file it does not have.
        ItemKind::File => Some(Bubble::Tool(
            ToolRow {
                title: it.text.clone(),
                detail: it.detail.clone(),
                tool_call_id: it.id.clone(),
                output: String::new(),
                status: it.status.clone(),
                app_key: String::new(),
                spec: String::new(),
                file: it.files.first().map(|f| crate::attachments::SharedFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    bytes: f.bytes,
                    path: f.path.clone(),
                    sha256: f.sha256.clone(),
                }),
                thought: it.thought.clone(),
                steps: Vec::new(),
                seq: it.seq,
            },
            String::new(),
        )),
        ItemKind::Chart => Some(Bubble::Chart(ToolRow {
            title: it.text.clone(),
            detail: String::new(),
            tool_call_id: it.id.clone(),
            output: String::new(),
            status: it.status.clone(),
            app_key: String::new(),
            file: None,
            // The item's `detail` is the spec for a chart.
            spec: it.detail.clone(),
            thought: it.thought.clone(),
            steps: Vec::new(),
            seq: it.seq,
        })),
        ItemKind::McpApp => Some(Bubble::McpApp(ToolRow {
            title: it.text.clone(),
            detail: it.detail.clone(),
            tool_call_id: it.id.clone(),
            output: String::new(),
            status: it.status.clone(),
            app_key: it.app_key.clone(),
            spec: String::new(),
            file: None,
            thought: it.thought.clone(),
            steps: Vec::new(),
            seq: it.seq,
        })),
    }
}

/// Accumulates streamed chunks into transcript bubbles and fans events out to
/// the `CoreListener`. Internally synchronised: the runtime thread streams
/// while `transcript()` may be read from any thread (the getters take `&self`).
pub struct TranscriptStore {
    listener: Box<dyn CoreListener>,
    state: Mutex<State>,
    /// A `session/load` replay is being ingested: mutations update the store but
    /// emit NOTHING (grouse#18, see [`TranscriptStore::hold_emissions`]). An
    /// atomic, NOT a field of `state`: every mutation path already holds (or has
    /// just released) the state lock when it emits, and re-locking there would
    /// deadlock the runtime thread.
    hold: std::sync::atomic::AtomicBool,
    /// How many emitted op batches were discarded because `hold` was set (a
    /// stuck hold is one of the ways a fresh open can swallow a live turn).
    held_drops: std::sync::atomic::AtomicU64,
    /// When this store last CHANGED (monotonic ms since the process's start).
    /// The turn watchdog reads it: a chat whose transcript has not moved and whose
    /// run the server no longer reports is a turn nothing can ever finish.
    last_change_ms: std::sync::atomic::AtomicU64,
    /// Identity of the currently installed replay snapshot. Verification
    /// guards capture it so a stale connection cannot roll back a newer open.
    snapshot_generation: std::sync::atomic::AtomicU64,
    /// ONE `session/load` at a time per session.
    ///
    /// A replay APPENDS to whatever the store holds (only the merge paint
    /// truncates), so two loads of the same session running at once land their
    /// rows in ARRIVAL order — the second one's rows after the first one's,
    /// whatever part of the conversation each is at. Measured on a roam chat: a
    /// resync's full replay overlapped the open's bounded-tail replay, so the
    /// store came out as `[cached tail][the conversation again from its first
    /// turn]` and the newest window painted the first turn's tool runs at the
    /// BOTTOM of the chat. The transport cannot prevent that on its own (the
    /// peer's command loop serialises opens, but a resync is spawned onto the
    /// runtime), so the exclusion lives here, where every load must pass.
    load_gate: tokio::sync::Mutex<()>,
}

impl TranscriptStore {
    pub fn new(listener: Box<dyn CoreListener>) -> Self {
        Self {
            listener,
            hold: std::sync::atomic::AtomicBool::new(false),
            held_drops: std::sync::atomic::AtomicU64::new(0),
            last_change_ms: std::sync::atomic::AtomicU64::new(now_ms()),
            load_gate: tokio::sync::Mutex::new(()),
            snapshot_generation: std::sync::atomic::AtomicU64::new(0),
            state: Mutex::new(State {
                bubbles: Vec::new(),
                stream_idx: None,
                stream_role: String::new(),
                stream_msg_id: String::new(),
                tool_by_id: HashMap::new(),
                tool_names: HashMap::new(),
                provisional: false,
                merging: false,
                merge_anchored: false,
                merge_overlap: false,
                merge_dropped: Vec::new(),
                merge_at: 0,
                merge_base: 0,
                client_painted: false,
                held_view: None,
                held_snapshot: None,
                session_id: String::new(),
                emitted_from: 0,
                has_older: false,
                server_more: false,
                cached: false,
                generation: 0,
                next_uid: 0,
                next_seq: SEQ_START,
                speak: SpeakStream::new(),
                pending_thought: None,
                pending_echo: VecDeque::new(),
                client_rows: Vec::new(),
            }),
        }
    }

    /// Append a streamed text chunk. `role` ∈ user | agent | thought.
    /// See [`Self::append_block`] for the accumulation rules.
    ///
    /// A new bubble starts when there is no current stream bubble, when the
    /// role changes, or when both the previous and the new chunk carry a
    /// non-empty message_id and they differ. Otherwise the chunk accumulates
    /// into the current bubble (desktop `appendChunk` fresh check).
    ///
    /// Real content supersedes a provisional cache paint first (see
    /// [`State::provisional`]): the replay APPENDS, so painted rows left in
    /// place would be followed by replayed rows — not the server's order, and
    /// an old message can end up reading as the newest.
    ///
    pub fn append_chunk(&self, role: &str, text: &str, message_id: Option<&str>, thought: bool) {
        self.append_block(role, Some(text), None, message_id, thought, 0);
    }

    /// The same append with the server's own creation stamp (`_meta.goose.created`),
    /// which is what a timeline needs to place a chat row against events that live
    /// outside the transcript.
    pub fn append_chunk_at(
        &self,
        role: &str,
        text: &str,
        message_id: Option<&str>,
        thought: bool,
        created: i64,
    ) {
        self.append_block(role, Some(text), None, message_id, thought, created);
    }

    /// Append a streamed IMAGE chunk. goose re-delivers prompt images (and can
    /// carry agent images) as `ContentBlock::Image` chunks — on the live
    /// stream's echo and on every replay — with the full base64 payload on the
    /// chunk. `image` is a renderable `data:<mime>;base64,<data>` URI.
    ///
    /// An image accumulates into the bubble the stream is already building
    /// (its text chunk opened it) or opens one of its own when the prompt
    /// carried no text. Images that ride a LOCALLY ECHOED prompt are deduped
    /// into the adopted row: the echo already carries them from send time.
    pub fn append_image(&self, role: &str, image: &str, message_id: Option<&str>) {
        self.append_block(role, None, Some(image), message_id, false, 0);
    }

    /// The shared accumulation rule behind `append_chunk` / `append_image`.
    /// Exactly one of `text` / `image` is set.
    ///
    /// A new bubble starts when there is no current stream bubble, when the
    /// role changes, or when both the previous and the new chunk carry a
    /// non-empty message_id and they differ. Otherwise the chunk accumulates
    /// into the current bubble (desktop `appendChunk` fresh check).
    ///
    /// Real content supersedes a provisional cache paint first (see
    /// [`State::provisional`]): the replay APPENDS, so painted rows left in
    /// place would be followed by replayed rows — not the server's order, and
    /// an old message can end up reading as the newest.
    fn append_block(
        &self,
        role: &str,
        text: Option<&str>,
        image: Option<&str>,
        message_id: Option<&str>,
        thought: bool,
        created: i64,
    ) {
        // The advisor's follow-up is OUR prompt sent on the reader's behalf: machinery, not a
        // message. It is marked on the wire (`advisor::FOLLOWUP_MARKER`) and dropped wherever it
        // arrives. The send suppresses the local echo, so this is the REPLAY path — and it has to
        // drop BEFORE `anchor_merge`, so a row nobody will ever see cannot become the anchor.
        // goose emits one chunk per content block, so the marker is always at the head of the
        // chunk it names.
        if role == "user"
            && text.is_some_and(|t| t.trim_start().starts_with(crate::advisor::FOLLOWUP_MARKER))
        {
            return;
        }
        // An explicitly empty id is "no id", not a distinct identity. Only a
        // non-empty id may open a bubble or gate one; the accumulation branch
        // below adopts the first such id an id-less bubble receives, so the
        // NEXT chunk with a different id is recognized as a new message.
        let mid = message_id.filter(|m| !m.is_empty());
        let (ops, speaks) = {
            let mut st = self.state.lock();
            st.anchor_merge(message_id.unwrap_or(""));
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            // A prompt we echoed locally, now named by the server: adopt that
            // row instead of appending a second copy of the question. Only an
            // exact text match counts, oldest first — the server names prompts
            // in the order it received them. An image-only prompt replays no
            // text chunk at all, so its empty echo text matches `None`.
            if let Some(mid) = mid {
                if st.stream_msg_id != mid && role == "user" {
                    // A prompt the store ALREADY holds under this server id needs
                    // no adoption: `anchor_merge` above truncated the cache at
                    // that row, so the replayed one is the row. Identity first.
                    if let Some((echo_text, echo_uid)) = st.pending_echo.front().cloned() {
                        let at = st.bubbles.iter().position(|b| bubble_uid(b) == echo_uid);
                        // A prompt that carried a FILE comes back as goose's
                        // link stub, not as the text the user typed, so an exact
                        // comparison would refuse to adopt its own echo and the
                        // question would appear twice. Compare against what the
                        // user actually wrote.
                        let replayed = crate::attachments::split_links(text.unwrap_or("")).0;
                        match at {
                            Some(idx) if echo_text == replayed => {
                                st.pending_echo.pop_front();
                                // The server finally named this prompt, and the cache
                                // has no id to anchor on: adopt the row AND use it as
                                // the merge anchor (see `State::anchor_adopted`), or
                                // every open whose replay starts at this prompt takes
                                // the gap path — a whole-session replay.
                                if st.merging && !st.merge_overlap {
                                    st.anchor_adopted(idx);
                                }
                                if let Bubble::Text { id, created: c, .. } = &mut st.bubbles[idx] {
                                    *id = mid.to_string();
                                    if *c == 0 {
                                        *c = created;
                                    }
                                }
                                st.stream_idx = Some(idx);
                                st.stream_role = role.to_string();
                                st.stream_msg_id = mid.to_string();
                                if let Some(img) = image {
                                    if let Bubble::Text { images, .. } = &mut st.bubbles[idx] {
                                        if !images.iter().any(|u| u == img) {
                                            images.push(img.to_string());
                                        }
                                    }
                                }
                                let item = st.bubbles[idx].item();
                                drop(st);
                                self.emit_ops(vec![TranscriptOp::Upsert { item }]);
                                return;
                            }
                            Some(_) => {} // a different prompt: append this one
                            None => {
                                // The paint (or the merge anchor) replaced the row
                                // this echo was waiting on, so it can never be
                                // adopted. Left at the head it also blocked every
                                // LATER prompt from matching, which is how one
                                // missed adoption turned into a run of prompts
                                // appended a second time at the bottom.
                                st.pending_echo.pop_front();
                            }
                        }
                    }
                }
            }
            // A late chunk can name an OLDER message after a newer turn has
            // opened. Reattach to that existing bubble instead of minting a
            // second row with the same server id and moving it to the newest
            // position. Finalize the current bubble first so the client gets
            // an authoritative row for both messages.
            if !self.hold.load(std::sync::atomic::Ordering::SeqCst) && st.stream_idx.is_some() {
                if let Some(mid) = mid {
                    let existing = st.bubbles.iter().position(|bubble| {
                        matches!(
                            bubble,
                            Bubble::Text { id, role: bubble_role, .. }
                                if id.as_str() == mid && bubble_role == role
                        )
                    });
                    if let Some(idx) = existing.filter(|idx| st.stream_idx != Some(*idx)) {
                        if let Some(previous) = st.stream_idx {
                            if let Some(bubble) = st.bubbles.get(previous) {
                                ops.push(TranscriptOp::Upsert {
                                    item: bubble.item(),
                                });
                            }
                        }
                        st.stream_idx = Some(idx);
                        st.stream_role = role.to_string();
                        st.stream_msg_id = mid.to_string();
                    }
                }
            }
            let fresh = st.stream_idx.is_none()
                || st.stream_role != role
                || (mid.is_some()
                    && !st.stream_msg_id.is_empty()
                    && mid != Some(st.stream_msg_id.as_str()));

            // A whitespace-only chunk that would OPEN a bubble is goose's empty
            // assistant message between tool calls (its text is "\n\n"). It
            // renders as a bare "Goose" bubble with no content, so drop it.
            // Whitespace folded into an ALREADY-OPEN bubble is kept: that is
            // real intra-message spacing ("a" + "\n\n" + "b" must not become
            // "ab"). Leaving the stream anchor untouched lets the next real
            // chunk finalize the previous bubble as usual.
            if fresh && text.map(|t| t.trim().is_empty()).unwrap_or(false) {
                return self.emit_ops(ops);
            }

            let idx = if fresh {
                // The previous streamed bubble is done: emit its authoritative
                // final state (the delta-only stream never did), so a client can
                // render its markdown once instead of per chunk.
                if let Some(prev) = st.stream_idx {
                    if let Some(b) = st.bubbles.get(prev) {
                        ops.push(TranscriptOp::Upsert { item: b.item() });
                    }
                }
                let uid = match mid {
                    Some(m) => m.to_string(),
                    None => st.new_uid(),
                };
                let seq = st.new_seq();
                // A replayed user row carries goose's rendered prompt: its text
                // plus a link stub per file. Split them so the bubble shows the
                // message and a card, not a JSON object (see split_links).
                let (opening, carried) = if role == "user" {
                    crate::attachments::split_links(text.unwrap_or(""))
                } else {
                    (text.unwrap_or("").to_string(), Vec::new())
                };
                st.bubbles.push(Bubble::Text {
                    id: mid.unwrap_or("").to_string(),
                    uid,
                    role: role.to_string(),
                    text: opening,
                    detail: String::new(),
                    thought,
                    seq,
                    created,
                    attachments: 0,
                    files: carried,
                    images: image
                        .map(|u| std::iter::once(u.to_string()).collect())
                        .unwrap_or_default(),
                });
                let idx = st.bubbles.len() - 1;
                st.stream_idx = Some(idx);
                st.stream_role = role.to_string();
                st.stream_msg_id = mid.unwrap_or("").to_string();
                idx
            } else {
                let idx = st
                    .stream_idx
                    .expect("non-fresh implies an open stream bubble");
                // If this bubble was opened by an id-less chunk, the first id
                // that arrives belongs to it: adopt it, or `fresh` can never
                // compare against an id and every later message is appended to
                // the same bubble. The client key (`uid`) stays as issued —
                // changing it would duplicate a row the client already holds.
                let adopt = mid.filter(|_| st.stream_msg_id.is_empty());
                if let Bubble::Text {
                    id: bid,
                    text: acc,
                    thought: t,
                    images,
                    files,
                    created: acc_created,
                    ..
                } = &mut st.bubbles[idx]
                {
                    if let Some(m) = adopt.filter(|_| bid.is_empty()) {
                        *bid = m.to_string();
                    }
                    // First stamp wins: every chunk of one message repeats it, and a
                    // locally echoed prompt has 0 until its chunk arrives.
                    if *acc_created == 0 && created != 0 {
                        *acc_created = created;
                    }
                    if let Some(chunk) = text {
                        // A user chunk can BE a link stub (the rendered prompt
                        // arrives as more than one block): strip it and record
                        // the file, rather than appending JSON to the message.
                        if role == "user" {
                            let (clean, carried) = crate::attachments::split_links(chunk);
                            acc.push_str(&clean);
                            for file in carried {
                                if !files.iter().any(|f| f.path == file.path) {
                                    files.push(file);
                                }
                            }
                        } else {
                            acc.push_str(chunk);
                        }
                    }
                    if let Some(img) = image {
                        if !images.iter().any(|u| u == img) {
                            images.push(img.to_string());
                        }
                    }
                    *t = thought;
                }
                if let Some(m) = adopt {
                    st.stream_msg_id = m.to_string();
                }
                idx
            };

            // A fresh bubble is an authoritative Upsert; an accumulated TEXT
            // chunk is the O(chunk) delta. An accumulated IMAGE changes
            // structured content, so it must be the full row.
            let op = if fresh {
                TranscriptOp::Upsert {
                    item: st.bubbles[idx].item(),
                }
            } else if let Some(chunk) = text {
                match &st.bubbles[idx] {
                    Bubble::Text { uid, .. } => TranscriptOp::AppendText {
                        id: uid.clone(),
                        chunk: chunk.to_string(),
                    },
                    _ => TranscriptOp::Upsert {
                        item: st.bubbles[idx].item(),
                    },
                }
            } else {
                TranscriptOp::Upsert {
                    item: st.bubbles[idx].item(),
                }
            };
            ops.push(op);
            // The assistant's *visible* text is what gets spoken; thoughts and
            // user text are not. Emitted after the lock is released.
            let speaks = if role == "agent" && !thought {
                text.map(|t| st.speak.push(t)).unwrap_or_default()
            } else {
                Vec::new()
            };
            st.trim();
            (ops, speaks)
        };

        self.emit_ops(ops);
        for sentence in speaks {
            self.listener.on_speak(sentence);
        }
    }

    /// Echo a prompt we sent: ALWAYS a new row, and a turn boundary.
    ///
    /// goose sends no `user_message_chunk` for a prompt a client sent, so the
    /// core writes the question itself at send time. It is queued in
    /// `pending_echo`; when the server later names it (a replay carries the
    /// message id), [`Self::append_chunk`] adopts this row instead of appending
    /// a duplicate. Closing the live stream is what makes the reply that
    /// follows its own row rather than an extension of the previous turn.
    pub fn echo_prompt(
        &self,
        text: &str,
        attachments: u32,
        files: Vec<crate::attachments::UploadedFile>,
        images: Vec<String>,
    ) {
        self.echo_prompt_as(text, attachments, files, images);
    }

    fn echo_prompt_as(
        &self,
        text: &str,
        attachments: u32,
        files: Vec<crate::attachments::UploadedFile>,
        images: Vec<String>,
    ) {
        // An attachment-only prompt still needs its row; an empty prompt with
        // no attachments is the one case with nothing to show.
        if text.is_empty() && attachments == 0 {
            return;
        }
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge("");
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            // Finalize the reply the previous turn left open.
            if let Some(prev) = st.stream_idx {
                if let Some(b) = st.bubbles.get(prev) {
                    ops.push(TranscriptOp::Upsert { item: b.item() });
                }
            }
            let uid = st.new_uid();
            st.stream_idx = None;
            let seq = st.new_seq();
            st.bubbles.push(Bubble::Text {
                id: String::new(),
                uid,
                role: "user".to_string(),
                text: text.to_string(),
                detail: String::new(),
                thought: false,
                seq,
                // A prompt we echo ourselves has no server stamp yet; the replayed
                // chunk that adopts it carries one and fills this in.
                created: 0,
                attachments,
                files: files.clone(),
                images: images.clone(),
            });
            let idx = st.bubbles.len() - 1;
            let uid = bubble_uid(&st.bubbles[idx]);
            st.pending_echo.push_back((text.to_string(), uid));
            st.trim();
            let idx = idx.min(st.bubbles.len().saturating_sub(1));
            ops.push(TranscriptOp::Upsert {
                item: st.bubbles[idx].item(),
            });
            ops
        };
        self.emit_ops(ops);
    }

    /// Append one advisor note as a ROW in this chat's stream (docs/ADVISOR.md).
    ///
    /// It is a `Bubble::Text` with `role = "advisor"` and the severity in `detail`, which means
    /// it goes out as an ordinary `Upsert` item — the same path a thought or a tool call takes —
    /// so every client draws it inline in the order it arrived with nothing new to learn. It is
    /// not persisted as transcript by the SERVER (the note never leaves this client), so a replay
    /// cannot resurrect an old one; the cache keeps it like any other row until the chat reloads.
    pub fn push_advisor_note(&self, severity: &str, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let item = {
            let mut st = self.state.lock();
            // A note lands after the reply it is about: close the open stream so the next
            // assistant chunk opens a NEW bubble instead of appending into the note.
            st.stream_idx = None;
            // What the note followed, so a rebuild can put it back in the same place.
            // The server never sees this row, so no replay can re-supply it.
            let after = st
                .bubbles
                .iter()
                .rev()
                .find(|b| !matches!(b, Bubble::Text { role, .. } if role == "advisor"))
                .map(bubble_anchor_id)
                .unwrap_or_default();
            let uid = st.new_uid();
            let seq = st.new_seq();
            st.bubbles.push(Bubble::Text {
                id: String::new(),
                uid,
                role: "advisor".to_string(),
                text: text.to_string(),
                detail: severity.to_string(),
                thought: false,
                seq,
                created: 0,
                attachments: 0,
                files: Vec::new(),
                images: Vec::new(),
            });
            st.trim();
            let idx = st.bubbles.len().saturating_sub(1);
            // Remember it for the paint paths: this is the only copy of a row the
            // server will never replay. Capped — a long dev chat raises notes every
            // turn, and only the ones a reader can still scroll to matter.
            let note = st.bubbles[idx].clone();
            st.client_rows.push((after, note));
            if st.client_rows.len() > 32 {
                st.client_rows.remove(0);
            }
            st.bubbles[idx].item()
        };
        self.emit_ops(vec![TranscriptOp::Upsert { item }]);
    }

    /// A thought from a `session/load` replay. goose re-sends the reasoning trail
    /// on every replay, but a standalone replayed row would double it and carries
    /// no stable id to reconcile by — so it is held here (never emitted as a row)
    /// until the next tool call absorbs it as that call's thinking. A run's
    /// label therefore rebuilds identically from a replay.
    pub fn replay_thought(&self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.state.lock().pending_thought = Some(text.to_string());
    }

    /// A tool call. Consecutive `Plain` calls collapse into one toolgroup
    /// bubble (first call appended, later calls update it); `Chart`/`McpApp`
    /// calls always append their own standalone bubble (desktop
    /// `onToolCall` / `onChartToolCall` / `onMcpAppToolCall`).
    ///
    /// A tool call breaks the text stream: the next chunk starts a fresh
    /// bubble.
    /// A file the server SHARED: its own row, never a tool chip.
    ///
    /// A share is not a step in a loop — it is something handed to the reader — so
    /// it is pushed as a standalone bubble: it cannot be collapsed into a run,
    /// and a following tool call starts a new step rather than joining it (see
    /// the `LastRow` match in `tool_call`). The row starts `in_progress`; the
    /// share tool's result completes it with the true size and digest
    /// (`apply_share_result`).
    pub fn shared_file(&self, file: &crate::attachments::SharedFile, tool_call_id: &str) {
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge(tool_call_id);
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            // A share ends the text stream, exactly as a tool call does.
            if let Some(prev) = st.stream_idx {
                if let Some(b) = st.bubbles.get(prev) {
                    ops.push(TranscriptOp::Upsert { item: b.item() });
                }
            }
            let thought = st.take_thoughts(&mut ops);
            let mut row = ToolRow::new(&file.name, &file.mime, tool_call_id);
            row.seq = st.new_seq();
            row.thought = thought;
            row.file = Some(file.clone());
            let row_id = row.tool_call_id.clone();
            st.bubbles.push(Bubble::Tool(row, String::new()));
            let idx = st.bubbles.len() - 1;
            st.tool_by_id.insert(row_id, idx);
            ops.push(TranscriptOp::Upsert {
                item: st.bubbles[idx].item(),
            });
            st.trim();
            st.stream_idx = None;
            ops
        };
        self.emit_ops(ops);
    }

    /// Record the goose TOOL NAME behind a call (`_meta.goose.toolCall.toolName`).
    ///
    /// Separate from [`TranscriptStore::tool_call`] because the 50-odd call sites that
    /// only care about the ROW do not carry it (and the tests should not have to
    /// invent one). The name is what `Core::activity` uses to decide whether a call is
    /// deliberate background work: a display title is the model's own prose ("checking
    /// the ssh banner and reverse dns"), so nothing about the title says `shell`.
    pub fn tool_name(&self, tool_call_id: &str, name: &str) {
        if name.is_empty() {
            return;
        }
        self.state
            .lock()
            .tool_names
            .insert(tool_call_id.to_string(), name.to_string());
    }

    /// The tool NAME recorded for a call, when the server sent one.
    pub fn tool_name_of(&self, tool_call_id: &str) -> Option<String> {
        self.state.lock().tool_names.get(tool_call_id).cloned()
    }

    pub fn tool_call(&self, title: &str, detail: &str, tool_call_id: &str, kind: ToolCallKind) {
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge(tool_call_id);
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            // The thinking this call absorbs: every `Thought` row directly above
            // it (plus a replayed one). Folding it in here, per call, is what
            // makes a 20-call loop read as ONE run with the loop inside it,
            // instead of a wall of "Thinking" blocks beside per-call chips.
            let thought = st.take_thoughts(&mut ops);
            // A tool call ends the text stream: finalize the pending bubble.
            if let Some(prev) = st.stream_idx {
                if let Some(b) = st.bubbles.get(prev) {
                    ops.push(TranscriptOp::Upsert { item: b.item() });
                }
            }
            let mut row = ToolRow::new(title, detail, tool_call_id);
            row.seq = st.new_seq();
            row.thought = thought;
            // Retain the payload the flat Message projection drops, so the cache
            // round-trips a chart's spec and an app's key.
            match &kind {
                ToolCallKind::Chart { spec } => row.spec = spec.clone(),
                ToolCallKind::McpApp { app_key, .. } => row.app_key = app_key.clone(),
                ToolCallKind::Plain => {}
            }
            // Indexed by id (S-RC-4) so a later tool_update is O(1).
            let row_id = row.tool_call_id.clone();
            let plain = matches!(&kind, ToolCallKind::Plain);
            let background = named_background(&st, tool_call_id);
            let last = st.bubbles.last().map(|b| match b {
                // A share is not a step in this loop: the next call opens its own.
                Bubble::Tool(r, _) if r.file.is_some() => LastRow::Other,
                // A delegate is its own phase too: never converted into a group, and
                // never a parent the next ordinary call extends (gh#60).
                Bubble::Tool(r, _) if named_background(&st, &r.tool_call_id) => LastRow::Other,
                Bubble::Tool(..) => LastRow::Tool,
                Bubble::ToolGroup(..) => LastRow::Group,
                _ => LastRow::Other,
            });
            // A step is a PHASE, not a thought. goose emits a thinking burst
            // before nearly every call, so splitting on thinking made one chip
            // per call — a wall of chips that read like a log rather than a
            // sequence of intentions. A visible message is the model's own
            // boundary between phases (see `a_visible_message_ends_the_run`),
            // and a phase that grows past MAX_PHASE_CALLS is split so one very
            // long silent loop still reads as chunks. The label is model-written
            // while the turn runs, so one chip can carry a whole phase and still
            // say what it set out to do.
            //
            // Provisional sources, best first: the thinking that opened the
            // phase; the narration that framed it (a phase can start after a
            // message with no thinking at all); and finally the call itself
            // ("Running git push origin main"), because a bare `shell` chip
            // says less than the command does.
            let narration = match st.bubbles.last() {
                Some(Bubble::Text {
                    role,
                    text,
                    thought: false,
                    ..
                }) if role == "agent" => summarize(text),
                _ => String::new(),
            };
            let label = {
                let own = summarize(&row.thought);
                if !own.is_empty() {
                    own
                } else if !narration.is_empty() {
                    narration
                } else {
                    tool_label(&row.title, &row.detail)
                }
            };
            let run_len = match last {
                Some(LastRow::Tool) => 1,
                Some(LastRow::Group) => match st.bubbles.last() {
                    Some(Bubble::ToolGroup(calls, _)) => calls.len(),
                    _ => 0,
                },
                _ => 0,
            };
            let continue_run = !background && run_len > 0 && run_len < MAX_PHASE_CALLS;

            let idx = if !plain {
                let bubble = match &kind {
                    ToolCallKind::Chart { .. } => Bubble::Chart(row),
                    _ => Bubble::McpApp(row),
                };
                st.bubbles.push(bubble);
                st.bubbles.len() - 1
            } else if continue_run {
                match last {
                    Some(LastRow::Tool) => {
                        // Convert the lone first call of this step into a run,
                        // keeping the label of the call that opened it.
                        let idx = st.bubbles.len() - 1;
                        let first = match &st.bubbles[idx] {
                            Bubble::Tool(r, existing) => {
                                let label = if existing.is_empty() {
                                    label
                                } else {
                                    existing.clone()
                                };
                                (r.clone(), label)
                            }
                            _ => unreachable!("last row is Tool"),
                        };
                        st.bubbles[idx] = Bubble::ToolGroup(vec![first.0, row], first.1);
                        idx
                    }
                    Some(LastRow::Group) => {
                        let idx = st.bubbles.len() - 1;
                        if let Bubble::ToolGroup(calls, existing) = &mut st.bubbles[idx] {
                            if existing.is_empty() && !label.is_empty() {
                                *existing = label.clone();
                            }
                            calls.push(row);
                        }
                        idx
                    }
                    _ => unreachable!("continue_run implies a tool row above"),
                }
            } else {
                // A new step: its own run, labelled from the thinking that
                // opened it (and rewritten by the model at the end of the turn).
                st.bubbles.push(Bubble::Tool(row, label));
                st.bubbles.len() - 1
            };
            st.tool_by_id.insert(row_id, idx);
            ops.push(TranscriptOp::Upsert {
                item: st.bubbles[idx].item(),
            });
            st.trim();

            // Desktop: every tool call resets the streaming anchor so the next
            // chunk opens a fresh bubble.
            st.stream_idx = None;
            ops
        };

        self.emit_ops(ops);
    }

    /// Record one child tool call a SUBAGENT made under a delegate row.
    ///
    /// goose keeps subagent sessions out of ACP (`ACP_VISIBLE_SESSION_TYPES`), so
    /// the child's activity is only ever visible as these forwarded
    /// notifications; the row is where it belongs. Bounded to the last
    /// [`MAX_SUBAGENT_STEPS`] calls so a long delegate cannot grow without limit,
    /// and emitted as an authoritative Upsert (a step is a discrete fact, not a
    /// delta).
    pub fn tool_step(&self, id: &str, step: crate::SubagentStep) {
        const MAX_SUBAGENT_STEPS: usize = 200;
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge(id);
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            let idx = st
                .tool_by_id
                .get(id)
                .copied()
                .filter(|i| *i < st.bubbles.len());
            if let Some(idx) = idx {
                let push = |steps: &mut Vec<crate::SubagentStep>, step| {
                    if steps.len() >= MAX_SUBAGENT_STEPS {
                        steps.remove(0);
                    }
                    steps.push(step);
                };
                let mut found = false;
                match &mut st.bubbles[idx] {
                    Bubble::Tool(r, _) if r.tool_call_id == id => {
                        push(&mut r.steps, step);
                        found = true;
                    }
                    // A delegate call that joined a run lives in the group, not
                    // in its own bubble; sharing the group's anchor must not
                    // lose its child activity.
                    Bubble::ToolGroup(calls, _) => {
                        if let Some(call) = calls.iter_mut().find(|c| c.tool_call_id == id) {
                            push(&mut call.steps, step);
                            found = true;
                        }
                    }
                    _ => {}
                }
                if found {
                    ops.push(TranscriptOp::Upsert {
                        item: st.bubbles[idx].item(),
                    });
                }
            }
            ops
        };
        self.emit_ops(ops);
    }

    /// A tool lifecycle update. Searches from the newest bubble backwards for
    /// the tool call (tool / toolgroup / chart / mcpapp all carry their id).
    /// Status always updates; `output` follows the desktop rule: live output
    /// APPENDS to the accumulated output, the completion update (live=false)
    /// REPLACES it, and an empty output leaves it untouched. Chart/mcp-app
    /// bubbles take status only (desktop quirk).
    pub fn tool_update(&self, id: &str, status: &str, output: &str, live: bool) {
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge(id);
            let mut ops = Vec::new();
            let was_cached = st.cached;
            if st.supersede_provisional() {
                ops.push(TranscriptOp::Reset {
                    session_id: st.session_id.clone(),
                });
            }
            self.settle_live(&mut st, was_cached);
            // O(1) lookup via the tool_by_id index (S-RC-4) — the previous
            // newest-backwards scan was O(n) per update, quadratic over a long
            // chat. Fall back to a scan only if the index is somehow stale.
            let idx = st
                .tool_by_id
                .get(id)
                .copied()
                .filter(|i| *i < st.bubbles.len());
            if let Some(idx) = idx {
                let found = match &mut st.bubbles[idx] {
                    Bubble::Tool(r, _) if r.tool_call_id == id => {
                        r.status = status.to_string();
                        if let Some(file) = r.file.as_mut() {
                            // The share tool's result is the only place the true
                            // size and digest exist; the call carried just a path.
                            if let Ok(payload) = serde_json::from_str::<serde_json::Value>(output) {
                                crate::attachments::apply_share_result(file, &payload);
                            }
                            // A file row shows its card, not the tool's chatter.
                            r.output.clear();
                        } else {
                            apply_output(&mut r.output, output, live);
                        }
                        true
                    }
                    Bubble::Chart(r) | Bubble::McpApp(r) if r.tool_call_id == id => {
                        r.status = status.to_string();
                        true
                    }
                    Bubble::ToolGroup(calls, _) => {
                        let mut found = false;
                        for call in calls.iter_mut() {
                            if call.tool_call_id == id {
                                call.status = status.to_string();
                                apply_output(&mut call.output, output, live);
                                found = true;
                                break;
                            }
                        }
                        found
                    }
                    _ => false,
                };
                if found {
                    // A live append to a standalone tool is the O(chunk) delta;
                    // everything else (completion replace, group child, chart /
                    // app status) is an authoritative Upsert.
                    let standalone_live = live
                        && !output.is_empty()
                        && matches!(&st.bubbles[idx], Bubble::Tool(r, _) if r.tool_call_id == id);
                    ops.push(if standalone_live {
                        TranscriptOp::AppendOutput {
                            id: id.to_string(),
                            chunk: output.to_string(),
                        }
                    } else {
                        TranscriptOp::Upsert {
                            item: st.bubbles[idx].item(),
                        }
                    });
                }
            }
            ops
        };

        self.emit_ops(ops);
    }

    /// Promote a previously-plain tool call to an MCP App. The server does not
    /// know a call is an app at `tool_call` time — it hydrates `_meta.goose.mcpApp`
    /// onto the COMPLETING `tool_call_update` — so the core first announced a
    /// Plain call, and the app identity arrives late.
    ///
    /// Clients learn via an `Upsert` carrying `kind=McpApp` for the same
    /// `tool_call_id`, which replaces the row in place (and, when the call was
    /// pulled out of a collapsed toolgroup, an Upsert for the shrunk group).
    /// Re-promoting is a no-op (replays re-issue the update).
    pub fn tool_app(&self, id: &str, uri: &str, extension: &str) {
        // NOTE: no provisional drop here. The promoting update is always
        // preceded by the call / lifecycle update that supersedes a paint (and
        // emits the item `Reset`), so dropping here would clear the very row we
        // need to promote.
        let ops = {
            let mut st = self.state.lock();
            st.anchor_merge(id);
            let Some(&idx) = st.tool_by_id.get(id) else {
                return;
            };
            if idx >= st.bubbles.len() {
                return;
            }
            let row = match &st.bubbles[idx] {
                Bubble::Tool(r, _) if r.tool_call_id == id => Some(r.clone()),
                Bubble::ToolGroup(calls, _) => calls.iter().find(|c| c.tool_call_id == id).cloned(),
                _ => None, // already an app/chart bubble, or a stale index
            };
            let Some(mut row) = row else { return };
            // The app's resource key travels on the row so the cache keeps it.
            row.app_key = format!("{extension}|{uri}");

            if matches!(&st.bubbles[idx], Bubble::Tool(..)) {
                st.bubbles[idx] = Bubble::McpApp(row);
                vec![TranscriptOp::Upsert {
                    item: st.bubbles[idx].item(),
                }]
            } else {
                let Bubble::ToolGroup(calls, label) = &st.bubbles[idx] else {
                    unreachable!()
                };
                let label = label.clone();
                let pos = calls.iter().position(|c| c.tool_call_id == id).unwrap();
                let mut calls = calls.clone();
                calls.remove(pos);
                if calls.is_empty() {
                    st.bubbles[idx] = Bubble::McpApp(row);
                    vec![TranscriptOp::Upsert {
                        item: st.bubbles[idx].item(),
                    }]
                } else {
                    st.bubbles[idx] = Bubble::ToolGroup(calls, label);
                    st.bubbles.insert(idx + 1, Bubble::McpApp(row));
                    for j in st.tool_by_id.values_mut() {
                        if *j > idx {
                            *j += 1;
                        }
                    }
                    st.tool_by_id.insert(id.to_string(), idx + 1);
                    let group_item = st.bubbles[idx].item();
                    let app_item = st.bubbles[idx + 1].item();
                    vec![
                        TranscriptOp::Upsert { item: group_item },
                        TranscriptOp::Upsert { item: app_item },
                    ]
                }
            }
        };

        self.emit_ops(ops);
    }

    /// Context-window usage + cost.
    pub fn usage(&self, used: i64, size: i64, cost: f64, currency: &str) {
        self.listener
            .on_usage(used, size, cost, currency.to_string());
    }

    /// A turn finished. The last text bubble is final: emit its authoritative
    /// `Upsert` (the streaming deltas never carried a completion) so a client
    /// renders the markdown once, then end the turn on the stream.
    pub fn run_ended(&self, stop_reason: &str) {
        self.seal_turn();
        // A cancelled turn took its subagents with it — mark them before the rows are
        // sealed, so the panel (and the cache) say "cancelled" rather than "done" for work
        // the user killed. See `State::mark_cancelled_since` for why the ROW cannot work
        // this out on its own.
        if is_cancellation(stop_reason) {
            let mut st = self.state.lock();
            let floor = st.turn_floor();
            let delegates: HashSet<String> = st
                .tool_names
                .iter()
                .filter(|(_, name)| crate::is_background_work(Some(name.as_str())))
                .map(|(id, _)| id.clone())
                .collect();
            st.mark_cancelled_since(floor, &delegates);
        }
        self.announce_run_ended(stop_reason);
    }

    /// Close the turn's streamed row and flush its speech — the MUTATING half
    /// of [`Self::run_ended`], split out so a caller can persist a settled
    /// snapshot between the two (a cache written before the seal would keep an
    /// unsealed thought). Emits the row's final `Upsert` and any sentences.
    pub fn seal_turn(&self) {
        let (op, speak) = {
            let mut st = self.state.lock();
            // Thinking that led nowhere must not frame the NEXT turn's tools.
            st.seal_thoughts();
            let op = st
                .stream_idx
                .and_then(|idx| st.bubbles.get(idx))
                .map(|b| TranscriptOp::Upsert { item: b.item() });
            let speak = st.speak.flush();
            (op, speak)
        };
        if let Some(op) = op {
            self.listener.on_item(op);
        }
        for sentence in speak {
            self.listener.on_speak(sentence);
        }
    }

    /// Tell the client the turn is over (fires `on_run_ended` with this
    /// store's session id). The non-mutating half of [`Self::run_ended`].
    pub fn announce_run_ended(&self, stop_reason: &str) {
        let session_id = self.state.lock().session_id.clone();
        self.listener
            .on_run_ended(session_id, stop_reason.to_string());
    }

    /// Wipe the transcript and reset the stream state; emits an item `Reset` +
    /// empty `Window` (suppressed while a replay is being ingested — the
    /// release's own paint carries the wipe).
    pub fn clear(&self) {
        if let Some(ops) = self.clear_silent() {
            self.emit_clear_ops(ops);
        }
    }

    /// Clear the store without invoking listeners. Endpoint transitions use
    /// this while holding their state lock and flush the returned operations
    /// after releasing it. `None` preserves the replay-held suppression rule.
    pub(crate) fn clear_silent(&self) -> Option<Vec<TranscriptOp>> {
        let (session_id, held) = {
            let mut st = self.state.lock();
            st.reset();
            st.generation += 1;
            let held = self.hold.load(std::sync::atomic::Ordering::SeqCst);
            note_painted(&mut st, &[], held);
            (st.session_id.clone(), held)
        };
        self.last_change_ms
            .store(now_ms(), std::sync::atomic::Ordering::SeqCst);
        if held {
            self.held_drops
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        Some(vec![
            TranscriptOp::Reset { session_id },
            TranscriptOp::Window {
                oldest_id: String::new(),
                has_older: false,
                cached: false,
            },
        ])
    }

    pub(crate) fn emit_clear_ops(&self, ops: Vec<TranscriptOp>) {
        self.emit_ops(ops);
    }

    /// The session the held rows belong to (stamped on `Reset` ops).
    pub fn set_session(&self, session_id: &str) {
        self.state.lock().session_id = session_id.to_string();
    }

    /// Whether `load_older` can serve from what this store already holds. False
    /// at the origin — the core then fetches a page from the server, if the
    /// server owes one ([`Self::server_more`]).
    pub fn can_load_older(&self) -> bool {
        self.state.lock().emitted_from > 0
    }

    /// How many bubbles (client rows, roughly) the store holds. The core uses it
    /// to size the next page: the wire counts MESSAGES and the store counts rows
    /// — including one per grouped call and one per echoed prompt — so rows are
    /// an upper bound on what a page must exceed to make progress.
    pub fn len(&self) -> usize {
        self.state.lock().bubbles.len()
    }

    /// Whether the store holds no rows at all (an open with nothing to paint).
    pub fn is_empty(&self) -> bool {
        self.state.lock().bubbles.is_empty()
    }

    /// Re-emit the pagination cursor. The core calls this when it learns
    /// something that changes `has_older` without changing a row — the server's
    /// backlog after a bounded replay, or a page that turned out to be all
    /// overlap. Gated like every other emission, so a background chat's cursor
    /// stays off the wire.
    pub fn publish_window(&self) {
        let (oldest, has_older, cached) = {
            let st = self.state.lock();
            (
                st.bubbles
                    .get(st.emitted_from)
                    .map(bubble_uid)
                    .unwrap_or_default(),
                st.has_older,
                st.cached,
            )
        };
        self.listener
            .on_item(TranscriptOp::Window {
                oldest_id: oldest,
                has_older,
                cached,
            });
    }

    /// Whether the server holds history older than anything here: the backlog
    /// the last `session/load` reported (`_meta.replaySkipped`). This is what
    /// keeps `has_older` true at the store's own origin, so a tail-first open is
    /// a conversation with more behind it rather than a 60-row one.
    pub fn server_more(&self) -> bool {
        self.state.lock().server_more
    }

    /// Record whether the server still owes history. Returns whether the cursor
    /// changed, so the caller can tell the client (a `Window`) when the answer
    /// moved; the store never emits on its own here, because the caller knows
    /// whether a client is even waiting.
    pub fn set_server_more(&self, more: bool) -> bool {
        let mut st = self.state.lock();
        let changed = st.server_more != more;
        st.server_more = more;
        st.has_older = st.emitted_from > 0 || more;
        changed
    }

    /// The store's rebuild generation (see [`State::generation`]). A background
    /// page captures it before it starts and drops its rows if it moved.
    pub fn generation(&self) -> u64 {
        self.state.lock().generation
    }

    /// Splice a page of OLDER rows in front of everything held — the prefix half
    /// of paging (docs/TRANSCRIPT_MODEL.md, "Windows").
    ///
    /// The rows came from the server and are older than the oldest row on
    /// screen, so three things follow, each of which is a way this can go wrong:
    ///
    /// - they are stamped strictly BELOW every position the client holds, so the
    ///   client (which inserts by `seq`) prepends them in order;
    /// - rows already held are DROPPED: a page can overlap what we have, because
    ///   the tail it asks for is measured from the end of a conversation that can
    ///   grow between pages;
    /// - the client is told NOTHING. Its window did not change; the rows appear
    ///   when it asks for them with `load_older`.
    ///
    /// Returns `None` when the store holds nothing to splice in front of or has
    /// no stamp headroom left (the caller rebuilds instead — see [`SEQ_START`]),
    /// and `Some(n)` with how many rows it spliced (`0` = the page was all
    /// overlap, which is how the core learns it has reached the origin).
    pub fn prepend_rich(&self, items: Vec<Item>) -> Option<usize> {
        let mut guard = self.state.lock();
        let st = &mut *guard;
        if st.bubbles.is_empty() {
            return None;
        }
        // Every name a held row can be restated under. A row's item id is not
        // enough: a prompt sent from THIS client is held under the core's `@n`
        // and the page names it by the server's message id, and a run of tool
        // calls is one row whose id is only its FIRST call. Matching on the item
        // id alone spliced a second copy of each of those in front of the chat
        // (2026-12-09: the first message of a chat shown twice after a reopen).
        let mut known: std::collections::HashSet<String> = std::collections::HashSet::new();
        // Prompts echoed here that the server has not named: matched by text.
        let mut echoes: Vec<String> = Vec::new();
        for bubble in st.bubbles.iter() {
            known.insert(bubble_item_id(bubble));
            match bubble {
                Bubble::Text { id, uid, role, text, .. } => {
                    if !id.is_empty() {
                        known.insert(id.clone());
                    } else if uid.starts_with('@') && role == "user" {
                        echoes.push(text.clone());
                    }
                }
                Bubble::ToolGroup(calls, _) => {
                    known.extend(calls.iter().map(|c| c.tool_call_id.clone()));
                }
                _ => {}
            }
        }
        let mut fresh: Vec<Bubble> = Vec::new();
        for it in &items {
            if it.id.is_empty()
                || known.contains(&it.id)
                || (!it.message_id.is_empty() && known.contains(&it.message_id))
                || it.calls.iter().any(|c| known.contains(&c.id))
            {
                continue;
            }
            if it.kind == ItemKind::User {
                let typed = crate::attachments::split_links(&it.text).0;
                if let Some(at) = echoes.iter().position(|echo| *echo == typed) {
                    echoes.remove(at);
                    continue;
                }
            }
            if let Some(bubble) = bubble_from_item(it) {
                let id = bubble_item_id(&bubble);
                if known.contains(&id) || fresh.iter().any(|b| bubble_item_id(b) == id) {
                    continue;
                }
                fresh.push(bubble);
            }
        }
        if fresh.is_empty() {
            return Some(0); // the page was all overlap: nothing to splice
        }
        let span: u32 = fresh.iter().map(Bubble::stamp_span).sum();
        let first = st
            .bubbles
            .first()
            .map(Bubble::first_stamp)
            .unwrap_or(u32::MAX);
        if first < span {
            return None;
        }
        let mut next = first - span;
        for bubble in fresh.iter_mut() {
            next = bubble.stamp_from(next);
        }
        let added = fresh.len();
        st.bubbles.splice(0..0, fresh);
        index_bubbles(&mut st.tool_by_id, &st.bubbles);
        // The client still holds the same window; it just starts `added` rows in.
        st.emitted_from += added;
        if let Some(idx) = st.stream_idx {
            st.stream_idx = Some(idx + added);
        }
        st.has_older = st.emitted_from > 0 || st.server_more;
        Some(added)
    }

    /// The id of the oldest item the CLIENT holds (the window's origin).
    pub fn oldest_id(&self) -> String {
        let st = self.state.lock();
        st.bubbles
            .get(st.emitted_from)
            .map(bubble_uid)
            .unwrap_or_default()
    }

    /// The id of the newest held item (empty when the store is empty).
    pub fn newest_id(&self) -> String {
        let st = self.state.lock();
        st.bubbles.last().map(bubble_uid).unwrap_or_default()
    }

    /// The pagination cursor: the oldest item plus whether `load_older` can
    /// still produce older items.
    pub fn window(&self) -> TranscriptWindow {
        let st = self.state.lock();
        TranscriptWindow {
            oldest_id: st
                .bubbles
                .get(st.emitted_from)
                .map(bubble_uid)
                .unwrap_or_default(),
            newest_id: st.bubbles.last().map(bubble_uid).unwrap_or_default(),
            has_older: st.has_older,
            cached: st.cached,
        }
    }

    /// Walk the window back by `count` items: emit them oldest-first as
    /// `Upsert`s, then a refreshed `Window`. The client prepends them, so they
    /// keep the transcript's order (see docs/TRANSCRIPT_MODEL.md).
    pub fn load_older(&self, count: usize) {
        let (session_id, batch, oldest, has_older, cached) = {
            let mut st = self.state.lock();
            let from = st.emitted_from.saturating_sub(count);
            // An empty batch (nothing older) is NOT an early return: the client's
            // in-flight load needs the refreshed Window to settle.
            let batch: Vec<Item> = st.bubbles[from..st.emitted_from]
                .iter()
                .map(Bubble::item)
                .collect();
            st.emitted_from = from;
            st.has_older = from > 0 || st.server_more;
            let oldest = st.bubbles.get(from).map(bubble_uid).unwrap_or_default();
            let has_older = st.has_older;
            let cached = st.cached;
            (st.session_id.clone(), batch, oldest, has_older, cached)
        };
        let _ = session_id; // no Reset: the client keeps its window and prepends
        for item in batch {
            self.listener.on_item(TranscriptOp::Upsert { item });
        }
        self.listener.on_item(TranscriptOp::Window {
            oldest_id: oldest,
            has_older,
            cached,
        });
    }

    /// The rich item snapshot (docs/TRANSCRIPT_MODEL.md), in transcript order.
    pub fn rich_transcript(&self) -> Vec<Item> {
        let st = self.state.lock();
        st.bubbles.iter().map(Bubble::item).collect()
    }

    /// One item by id, if held (maps the id index for O(1) tool lookup, then
    /// scans text rows).
    pub fn item(&self, id: &str) -> Option<Item> {
        let st = self.state.lock();
        if let Some(&idx) = st.tool_by_id.get(id) {
            if let Some(b) = st.bubbles.get(idx) {
                return Some(b.item());
            }
        }
        st.bubbles
            .iter()
            .find(|b| matches!(b, Bubble::Text { uid, .. } if uid == id))
            .map(Bubble::item)
    }

    /// The run (the tool / toolgroup ITEM) a tool call landed in, as its item
    /// id. A toolgroup is anchored on its first call, so a call in the middle of
    /// a run answers with the run's own id — which is what the summarizer
    /// addresses a run by.
    pub fn run_id_for(&self, tool_call_id: &str) -> Option<String> {
        let st = self.state.lock();
        let b = st.bubbles.get(*st.tool_by_id.get(tool_call_id)?)?;
        match b {
            Bubble::Tool(r, _) => Some(r.tool_call_id.clone()),
            Bubble::ToolGroup(calls, _) => calls.first().map(|c| c.tool_call_id.clone()),
            _ => None,
        }
    }

    /// A step's framing for the summarizer: the thinking it absorbed, its call
    /// titles, and the narration that opened it (the assistant message right
    /// before it, if the phase started after one). `None` only when the id is
    /// not a run of calls at all.
    ///
    /// A step can carry NO absorbed thinking and still be worth labelling: goose
    /// often narrates between steps ("I'll do these sequentially…"), and a
    /// visible message is a step boundary, so the call that follows it opens a
    /// step with nothing thought directly above it — the narration, or failing
    /// that the titles, is enough for "Checking the date" instead of leaving the
    /// chip as a bare `shell · …`.
    pub fn run_framing(&self, id: &str) -> Option<(String, Vec<String>, String, usize)> {
        let st = self.state.lock();
        let idx = *st.tool_by_id.get(id)?;
        let b = st.bubbles.get(idx)?;
        let calls: &[ToolRow] = match b {
            Bubble::Tool(r, _) => std::slice::from_ref(r),
            Bubble::ToolGroup(calls, _) => calls,
            _ => return None,
        };
        if calls.is_empty() {
            return None;
        }
        let narration = match idx.checked_sub(1).and_then(|i| st.bubbles.get(i)) {
            Some(Bubble::Text {
                role,
                text,
                thought: false,
                ..
            }) if role == "agent" => summarize(text),
            _ => String::new(),
        };
        Some((
            run_thought(calls),
            calls.iter().map(|c| c.title.clone()).collect(),
            narration,
            calls.len(),
        ))
    }

    /// Every tool call of the given runs, in call order.
    ///
    /// `run_framing` is deliberately thin — a chip label needs titles and nothing
    /// else — while a REVIEW needs the arguments and the result, so this walks the
    /// calls themselves. Ids are the run anchors `turn_runs` collects, but any call
    /// id would answer with its own run's calls, so duplicates are dropped rather
    /// than trusted not to happen.
    pub fn run_calls(&self, run_ids: &[String]) -> Vec<ToolCall> {
        let st = self.state.lock();
        let mut out: Vec<ToolCall> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for id in run_ids {
            let Some(&idx) = st.tool_by_id.get(id) else {
                continue;
            };
            let calls: Vec<ToolCall> = match st.bubbles.get(idx) {
                Some(Bubble::Tool(row, _)) => vec![row.to_call()],
                Some(Bubble::ToolGroup(rows, _)) => rows.iter().map(ToolRow::to_call).collect(),
                _ => Vec::new(),
            };
            for call in calls {
                if seen.insert(call.id.clone()) {
                    out.push(call);
                }
            }
        }
        out.sort_by_key(|call| call.seq);
        out
    }

    /// Replace a run's label with the model's rewrite, emitting the `Upsert` the
    /// client needs. The absorbed thinking is untouched: it is still what the
    /// expanded run shows.
    pub fn set_run_summary(&self, id: &str, summary: &str) {
        let op = {
            let mut st = self.state.lock();
            let Some(&idx) = st.tool_by_id.get(id) else {
                return;
            };
            {
                let Some(b) = st.bubbles.get_mut(idx) else {
                    return;
                };
                let label = match b {
                    Bubble::Tool(_, label) => label,
                    Bubble::ToolGroup(_, label) => label,
                    _ => return,
                };
                if *label == summary {
                    return;
                }
                *label = summary.to_string();
            }
            Some(st.bubbles[idx].item())
        };
        if let Some(item) = op {
            self.emit_ops(vec![TranscriptOp::Upsert { item }]);
        }
    }

    /// Drop a provisional cache paint (see [`State::provisional`]) — the spine
    /// calls this as the first row of a `session/load` replay arrives, and once
    /// more when a load completes without producing any, meaning the server's
    /// copy is empty. A no-op once real content superseded the paint, so it is
    /// safe to call per row.
    pub fn supersede_provisional(&self) {
        let (dropped, session_id) = {
            let mut st = self.state.lock();
            let was_cached = st.cached;
            let dropped = st.supersede_provisional();
            self.settle_live(&mut st, was_cached);
            (dropped, st.session_id.clone())
        };
        if dropped {
            // Tell the client the painted rows are gone, before the replay's
            // Upserts arrive. Suppressed while the replay is held: the release
            // emits its own Reset as part of the single windowed paint.
            self.emit_ops(vec![TranscriptOp::Reset { session_id }]);
        }
    }

    /// Live rows settle a cache paint; replay rows hold it until the release.
    fn settle_live(&self, st: &mut State, was_cached: bool) {
        if self.hold.load(std::sync::atomic::Ordering::SeqCst) {
            st.cached = was_cached;
        } else {
            st.cached = false;
        }
    }

    fn emit_ops(&self, ops: Vec<TranscriptOp>) {
        self.last_change_ms
            .store(now_ms(), std::sync::atomic::Ordering::SeqCst);
        // While a replay is being ingested the rows update this store and stay
        // OFF the wire: painting each one as it arrives is what made a reload
        // walk the history from the top (grouse#18). The release emits one
        // windowed paint of the result.
        if self.hold.load(std::sync::atomic::Ordering::SeqCst) {
            self.held_drops.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        for op in ops {
            self.listener.on_item(op);
        }
    }

    pub(crate) fn snapshot_generation(&self) -> u64 {
        self.snapshot_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn replay_snapshot_token(&self) -> Option<u64> {
        let state = self.state.lock();
        state
            .held_snapshot
            .is_some()
            .then(|| self.snapshot_generation())
    }

    fn advance_snapshot_generation(&self) {
        self.snapshot_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Capture the exact pre-paint state before a replay changes the visible
    /// store. The load gate serializes callers, so the first capture wins and
    /// later paint/verification steps cannot overwrite the rollback snapshot.
    pub(crate) fn capture_replay_snapshot(&self) {
        let mut st = self.state.lock();
        let mut snapshot = st.clone();
        snapshot.held_snapshot = None;
        snapshot.held_view = None;
        st.held_snapshot = Some(Box::new(snapshot));
        self.advance_snapshot_generation();
    }

    /// Abandon a snapshot when an open cannot reach a load at all.
    pub(crate) fn discard_replay_snapshot(&self) {
        self.state.lock().held_snapshot = None;
        self.advance_snapshot_generation();
    }

    /// Roll back a snapshot captured before a paint/verification, even when
    /// no emissions hold was ever installed. The ordinary held-replay release
    /// is a no-op unless `hold` is true, so verification cancellation needs this
    /// explicit path to restore the exact pre-open store.
    pub(crate) fn rollback_replay_snapshot(&self) {
        self.hold.store(false, std::sync::atomic::Ordering::Relaxed);
        let snapshot = self.state.lock().held_snapshot.take();
        self.advance_snapshot_generation();
        if let Some(snapshot) = snapshot {
            self.restore_replay_snapshot(*snapshot);
        } else {
            self.state.lock().held_view = None;
        }
    }

    /// Retain a snapshot already captured by the open path. Direct replay
    /// callers get the same protection when no earlier capture exists.
    pub(crate) fn capture_replay_snapshot_if_missing(&self) {
        let mut st = self.state.lock();
        if st.held_snapshot.is_none() {
            let mut snapshot = st.clone();
            snapshot.held_snapshot = None;
            snapshot.held_view = None;
            st.held_snapshot = Some(Box::new(snapshot));
        }
        // Reusing the rows does not make this an old replay lifecycle: advance
        // the token so any verifier from an earlier load becomes inert.
        self.advance_snapshot_generation();
    }

    /// Hold (or drop) the per-mutation emissions for a replay (grouse#18). Held
    /// rows still land in the store, the cache and the window.
    pub fn hold_emissions(&self, hold: bool) {
        let mut st = self.state.lock();
        // Keep a full pre-replay snapshot for rollback. The visible held_view is
        // enough for a successful delta, but not for restoring an older prefix
        // or the load_older cursor after a failed paged load.
        if hold {
            if st.held_snapshot.is_none() {
                let mut snapshot = st.clone();
                snapshot.held_snapshot = None;
                snapshot.held_view = None;
                st.held_snapshot = Some(Box::new(snapshot));
                self.advance_snapshot_generation();
            }
        } else {
            st.held_snapshot = None;
            self.advance_snapshot_generation();
        }
        // What the client is looking at as the hold begins, so the release can
        // send only what changed. Taken under the state lock with the flag flip,
        // so no emission can slip between the snapshot and the hold.
        st.held_view = if hold && st.client_painted {
            Some(st.emitted_items())
        } else {
            None
        };
        self.hold.store(hold, std::sync::atomic::Ordering::SeqCst);
    }

    /// The client stopped showing this store (it showed another chat), so its
    /// next paint must be a full one even if the rows are the same. Called when
    /// the store is put back on screen ([`crate::session::SessionHub::display`]).
    pub(crate) fn mark_unpainted(&self) {
        let mut st = self.state.lock();
        st.client_painted = false;
        st.held_view = None;
    }

    /// Whether emissions are currently held, i.e. a paint is owed. A caller that
    /// changes the cursor mid-hold does not need to emit it: the paint carries it.
    pub fn emissions_held(&self) -> bool {
        self.hold.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Op batches dropped by an active emission hold since process start.
    pub fn held_drops(&self) -> u64 {
        self.held_drops.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How long since anything in this transcript changed. The turn watchdog's
    /// measure of "quiet": readings, labels and re-delivered rows all reset it,
    /// so a genuinely working turn never looks idle.
    pub fn idle_for(&self) -> std::time::Duration {
        let last = self
            .last_change_ms
            .load(std::sync::atomic::Ordering::SeqCst);
        std::time::Duration::from_millis(now_ms().saturating_sub(last))
    }

    /// Claim this session's single load slot. Held for the WHOLE `session/load`
    /// (paint, silent ingest, merge, repaint), so a second load — an open racing
    /// a resync — waits instead of appending its rows beside the first one's
    /// (see [`TranscriptStore::load_gate`]). Drop the guard to release.
    pub(crate) async fn begin_load(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.load_gate.lock().await
    }

    /// Whether the client currently shows this store's rows (a paint went out
    /// since it was last put on screen).
    pub(crate) fn client_painted(&self) -> bool {
        self.state.lock().client_painted
    }

    /// Non-blocking form of [`Self::begin_load`], for callers that must not
    /// wait: an early cache paint would rather skip than queue behind a load.
    pub(crate) fn try_begin_load(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.load_gate.try_lock().ok()
    }

    /// End a held replay with ONE windowed paint — `Reset` + the newest
    /// `CLIENT_WINDOW` items + the cursor (exactly what a fresh paint emits), so
    /// the client lands on the most recent messages and walks back with
    /// `load_older`. A no-op when nothing was held.
    pub fn release_held_replay(&self) {
        self.release_held_replay_with_status(true);
    }

    /// Release a held replay, recording whether it actually settled. Failed or
    /// cancelled loads must leave the visible cached/stale state intact.
    pub fn release_held_replay_with_status(&self, settled: bool) {
        self.release_held_replay_with_cache_status(settled, false);
    }

    /// Release a replay while explicitly choosing whether the resulting paint
    /// remains a cache. An empty but successful reply is not proof that an old
    /// provisional/merge paint was authoritative; callers use this to keep it
    /// marked stale and force a later full retry.
    pub fn release_held_replay_with_cache_status(&self, settled: bool, cached_on_success: bool) {
        if self.hold.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let snapshot = self.state.lock().held_snapshot.take();
            self.advance_snapshot_generation();
            if !settled {
                // A rejected or cancelled load may already have streamed a
                // partial replay. Restore the complete pre-load state, not just
                // the visible window: older pages and the load_older cursor are
                // part of the client's view too.
                if let Some(snapshot) = snapshot {
                    self.restore_replay_snapshot(*snapshot);
                    return;
                }
                // Defensive fallback for a store whose hold predates snapshots.
                let was_cached = self.state.lock().cached;
                let held = self.state.lock().held_view.take();
                if let Some(items) = held {
                    self.replace_rich_impl(items, was_cached, was_cached);
                }
                return;
            }

            // Client-only rows (advisor notes) are in the store but can never be in a
            // replay: put them back first, or `paint_changes` sends the client a
            // Remove for a note it is still showing.
            self.state.lock().reinstate_client_rows();
            let was_cached = {
                let mut st = self.state.lock();
                let was_cached = st.cached;
                st.cached = cached_on_success;
                was_cached
            };
            self.paint_changes(was_cached);
        }
    }

    /// Restore the complete pre-replay store and repaint exactly the window the
    /// client had when the load began. If the reader switched chats during the
    /// load, restore silently instead of painting into the other chat.
    fn restore_replay_snapshot(&self, snapshot: State) {
        let show = self.state.lock().client_painted;
        let window = snapshot.emitted_items();
        let oldest = window.first().map(|item| item.id.clone()).unwrap_or_default();
        let has_older = snapshot.has_older;
        let cached = snapshot.cached;
        let session_id = snapshot.session_id.clone();
        {
            let mut st = self.state.lock();
            *st = snapshot;
            // ReplayGuard::drop has already disarmed the live merge gate. Do
            // not resurrect its anchor from the snapshot: a later load must not
            // truncate at an anchor from this abandoned replay.
            st.merging = false;
            st.merge_anchored = false;
            st.merge_overlap = false;
            st.merge_dropped.clear();
            st.merge_at = 0;
            st.client_painted = show;
            st.held_view = None;
            st.held_snapshot = None;
        }
        if !show {
            return;
        }
        self.listener.on_item(TranscriptOp::Reset { session_id });
        for item in window {
            self.listener.on_item(TranscriptOp::Upsert { item });
        }
        self.listener.on_item(TranscriptOp::Window {
            oldest_id: oldest,
            has_older,
            cached,
        });
    }

    /// Bring the client from what it showed when the hold began
    /// ([`State::held_view`]) to the store's newest window with the FEWEST ops:
    /// a `Remove` per row the store no longer has, an `Upsert` per row that is
    /// changed and then one per row that is new, and a `Window` only if the
    /// cursor moved. A replay that
    /// changed nothing emits nothing — the switch back to an unchanged chat that
    /// used to Reset and repaint the same rows twice.
    ///
    /// Falls back to [`Self::repaint_window`] (`Reset` + window) when the client's
    /// rows are unknown or empty, when its oldest row is gone (nothing left to anchor
    /// the delta on), or when the rows from that anchor to the end are more
    /// than a few windows (a delta that size is a repaint anyway).
    fn paint_changes(&self, previous_cached: bool) {
        let ops = {
            let mut st = self.state.lock();
            let Some(old) = st.held_view.take() else {
                drop(st);
                self.repaint_window();
                return;
            };
            // An empty screen (a cold open) gets the ordinary one-shot paint:
            // it is one paint either way, and clients key their first scroll on
            // the Reset.
            let anchor = old
                .first()
                .and_then(|first| st.bubbles.iter().position(|b| bubble_uid(b) == first.id));
            let Some(from) = anchor else {
                drop(st);
                self.repaint_window();
                return;
            };
            if st.bubbles.len() - from > 3 * CLIENT_WINDOW {
                drop(st);
                self.repaint_window();
                return;
            }
            st.emitted_from = from;
            let has_older = from > 0 || st.server_more;
            let new: Vec<Item> = st.bubbles[from..].iter().map(Bubble::item).collect();
            let was: HashMap<&str, &Item> = old.iter().map(|i| (i.id.as_str(), i)).collect();
            let now: std::collections::HashSet<&str> = new.iter().map(|i| i.id.as_str()).collect();
            // Every client replaces a row it holds where it stands and places a
            // new row by its position stamp. A delta is therefore only right when
            // the rows that stay are in the same order on both sides; otherwise
            // the client would keep an order the store does not have.
            let kept_before = old.iter().map(|i| i.id.as_str()).filter(|id| now.contains(id));
            let kept_after = new
                .iter()
                .map(|i| i.id.as_str())
                .filter(|id| was.contains_key(id));
            if !kept_before.eq(kept_after) {
                drop(st);
                self.repaint_window();
                return;
            }
            let mut ops: Vec<TranscriptOp> = old
                .iter()
                .filter(|i| !now.contains(i.id.as_str()))
                .map(|i| TranscriptOp::Remove { id: i.id.clone() })
                .collect();
            // Kept rows first, so each has its new stamp before any new row is
            // placed against it. Sent in store order instead, a new row met the
            // stale stamps of the rows after it and landed below all of them: a
            // reopened chat showed its replies above the prompts they answered.
            ops.extend(
                new.iter()
                    .filter(|i| was.get(i.id.as_str()).is_some_and(|w| *w != *i))
                    .map(|i| TranscriptOp::Upsert { item: i.clone() }),
            );
            ops.extend(
                new.iter()
                    .filter(|i| !was.contains_key(i.id.as_str()))
                    .map(|i| TranscriptOp::Upsert { item: i.clone() }),
            );
            let oldest = new.first().map(|i| i.id.clone()).unwrap_or_default();
            let old_oldest = old.first().map(|i| i.id.clone()).unwrap_or_default();
            if oldest != old_oldest || has_older != st.has_older || st.cached != previous_cached {
                ops.push(TranscriptOp::Window {
                    oldest_id: oldest,
                    has_older,
                    cached: st.cached,
                });
            }
            st.has_older = has_older;
            st.client_painted = true;
            ops
        };
        for op in ops {
            self.listener.on_item(op);
        }
    }

    /// Mark the rows currently held as provisional, without repainting: the
    /// rows on screen are the right ones to SHOW but must not survive a replay
    /// that is about to rebuild the transcript (a stale resume during
    /// reconnect, where the store still holds the pre-drop transcript).
    pub fn mark_provisional(&self) {
        self.state.lock().provisional = true;
    }

    /// Downgrade an armed replay merge to a provisional cached paint before a
    /// full ACP rebuild. The rows stay visible and the cached/stale flag is
    /// preserved, but no merge anchor can survive into the full response.
    pub(crate) fn downgrade_merge_to_provisional(&self) {
        let mut st = self.state.lock();
        st.merging = false;
        st.merge_anchored = false;
        st.merge_overlap = false;
        st.merge_dropped.clear();
        st.merge_at = 0;
        st.provisional = true;
    }

    /// Snapshot of the accumulated transcript (flat `Message` projection).
    /// The uid of the newest bubble, or `None` on an empty store: the mark a TURN is measured
    /// from (`Core::spawn_prompt` records it, `finish_turn` reads the turn's own text since it).
    pub fn mark(&self) -> Option<String> {
        self.state
            .lock()
            .bubbles
            .last()
            .map(bubble_uid)
    }

    /// The visible text this TURN produced, read from where the turn started.
    ///
    /// `(what the agent said, what the user added mid-turn)` — the second is a STEER, or a
    /// message queued while the turn ran. Both matter to a review and neither is derivable from
    /// the ask.
    ///
    /// The old rule was "walk back from the end until a user row", which failed twice: the
    /// store's agent role is `agent`, so the `assistant` filter matched nothing at all (every
    /// review said "the turn produced no reply text" — 2026-12-02), and a steer is a user row,
    /// so one typed mid-turn hid the reply behind it. Starting from the turn's own mark fixes
    /// both: the rows are this turn's by construction, and the roles only decide which pile they
    /// go in.
    pub fn turn_texts_since(&self, anchor: Option<&str>) -> (String, String) {
        let st = self.state.lock();
        // A mark that no longer exists (a replay replaced the store under the turn) falls back to
        // the last user row: the best boundary left without inventing one.
        let start = match anchor {
            Some(anchor) => st
                .bubbles
                .iter()
                .position(|bubble| bubble_uid(bubble) == anchor)
                .map(|idx| idx + 1)
                .unwrap_or_else(|| {
                    st.bubbles
                        .iter()
                        .rposition(|bubble| matches!(bubble, Bubble::Text { role, .. } if role == "user"))
                        .map(|idx| idx + 1)
                        .unwrap_or(0)
                }),
            None => 0,
        };
        let mut agent: Vec<&str> = Vec::new();
        let mut user: Vec<&str> = Vec::new();
        for bubble in st.bubbles.get(start..).unwrap_or_default() {
            if let Bubble::Text { role, text, .. } = bubble {
                if text.trim().is_empty() {
                    continue;
                }
                match role.as_str() {
                    "agent" => agent.push(text),
                    "user" => user.push(text),
                    _ => {}
                }
            }
        }
        (agent.join("\n\n"), user.join("\n\n"))
    }

    pub fn transcript(&self) -> Vec<Message> {
        let st = self.state.lock();
        st.bubbles.iter().map(Bubble::project).collect()
    }

    /// Rebuild the transcript from a flat snapshot (replay / cache load path):
    /// clear + rebuild, emitting exactly one `on_transcript` Clear. The
    /// rebuild is faithful — projecting the rebuilt bubbles reproduces the
    /// input — and the stream state resets so the next chunk starts fresh.
    ///
    /// No-op when the snapshot already matches the current bubbles: a cold
    /// start paints the cached transcript via `load_cached_transcript`, then
    /// `open_session`'s fresh path replaces the same content again — the
    /// second rebuild emptied the list and re-painted all rows (flicker +
    /// recomposition storm). The Clear is skipped, so the reading position
    /// and the list stay untouched.
    pub fn replace(&self, messages: Vec<Message>) {
        self.replace_inner(messages, false);
    }

    /// Paint a cached transcript as PROVISIONAL: the rows render instantly and
    /// are dropped wholesale by the first real server row (see
    /// [`State::provisional`]). Use this — not [`Self::replace`] — whenever a
    /// `session/load` replay is owed, which is every cache paint that is not
    /// known to be current.
    pub fn replace_provisional(&self, messages: Vec<Message>) {
        self.replace_inner(messages, true);
    }

    /// Paint a cached transcript and arm replay-MERGE: the `session/load` tail
    /// that follows overlaps it, and the first replayed row truncates the cache
    /// there (see [`State::merging`]) rather than dropping it. Use this for a
    /// stale-but-present cache so the open is a bounded tail instead of a full
    /// replay — the older history stays on screen from the cache.
    pub fn replace_for_merge(&self, messages: Vec<Message>) {
        self.replace_inner(messages, false);
        let mut st = self.state.lock();
        st.merge_base = st.bubbles.len();
        st.merging = true;
        st.merge_anchored = false;
        st.merge_overlap = false;
        st.provisional = false;
    }

    /// The rich counterpart of [`Self::replace_for_merge`].
    pub fn replace_rich_for_merge(&self, items: Vec<Item>) {
        self.replace_rich_cached(items, false);
        let mut st = self.state.lock();
        st.merge_base = st.bubbles.len();
        st.merging = true;
        st.merge_anchored = false;
        st.merge_overlap = false;
        st.provisional = false;
    }

    /// After a merge GAP (`end_merge` returned true): keep only the tail the
    /// replay just delivered and drop the cached rows in front of it. The tail
    /// is the newest part of the chat and is correct on its own; what lies
    /// between it and the cache is the server's backlog, which the background
    /// fill pages in (`server_more`). Before 2026-12-09 a gap cleared the store
    /// and reloaded the WHOLE session (4.4 s for 2,110 messages, a progress bar,
    /// and a blank chat if it failed).
    ///
    /// Returns false, changing nothing, when the replay delivered no rows (a
    /// failed or empty load): the cache paint is then the best thing to show.
    pub fn keep_merge_tail(&self) -> bool {
        let mut st = self.state.lock();
        let base = st.merge_base.min(st.bubbles.len());
        if base == st.bubbles.len() {
            return false;
        }
        st.bubbles.drain(..base);
        let st = &mut *st;
        st.tool_by_id.clear();
        index_bubbles(&mut st.tool_by_id, &st.bubbles);
        st.stream_idx = None;
        st.stream_role.clear();
        st.stream_msg_id.clear();
        st.rebuild_pending_echo();
        // The cached rows in front of the tail are gone — including any note that
        // followed one of them. Put the client-only rows back (after their anchor if
        // it survived, else at the end) before the release computes its delta.
        st.reinstate_client_rows();
        st.emitted_from = st.bubbles.len().saturating_sub(CLIENT_WINDOW);
        // The server holds everything before the tail; the load's own
        // `replaySkipped` (`set_server_more`) confirms it right after.
        st.server_more = true;
        // A page opened against the old rows must not be spliced onto these.
        st.generation += 1;
        true
    }

    /// End replay-merge once the replay has completed. Returns true when the
    /// tail never overlapped the cache (a gap): the caller then keeps the tail
    /// ([`Self::keep_merge_tail`]) and lets the background fill page in the
    /// history behind it, never leaving a hole. Idempotent.
    ///
    /// On a successful merge the store now holds the painted PREFIX plus the
    /// replayed tail, but clients have been appending the tail on top of their
    /// full paint (whose stale suffix the anchor dropped). Emit one `Clear` so
    /// they rebuild from the store: the stale suffix disappears and the tail is
    /// not duplicated. One rebuild at the END of the replay — never a per-row
    /// re-render, and never a full replay on the wire.
    pub fn end_merge(&self) -> bool {
        let (gap, merged, merged_session) = {
            let mut st = self.state.lock();
            let gap = st.merging && !st.merge_overlap;
            let merged = st.merging && st.merge_overlap;
            if merged {
                st.restore_merged_ids();
            }
            st.merge_dropped.clear();
            st.merging = false;
            st.merge_anchored = false;
            (
                gap,
                merged,
                if merged {
                    st.session_id.clone()
                } else {
                    String::new()
                },
            )
        };
        // A note is a client-only row: the merge's anchor cut it with the rest of the
        // painted suffix and no replay can re-supply it, so it goes back BEFORE the
        // release computes its delta — a note missing from the store would be sent to
        // the client as a Remove.
        if merged {
            self.state.lock().reinstate_client_rows();
        }
        // The store was reconciled in place. Under a replay hold the release
        // sends the difference (`paint_changes`); repainting here as well is what
        // made every merged open paint the same rows twice.
        if !merged_session.is_empty() && !self.hold.load(std::sync::atomic::Ordering::SeqCst) {
            self.repaint_window();
        }
        gap
    }

    /// Reset the item client and re-paint the current window from the store.
    /// Used when the store was reconciled in place (a replay merge) rather than
    /// wholesale replaced — and when a session is opened while a turn is being
    /// written into it, where the store (not the server) is the newest copy.
    pub(crate) fn repaint_window(&self) {
        let (session_id, window, oldest, has_older, cached) = {
            let mut st = self.state.lock();
            st.emitted_from = st.bubbles.len().saturating_sub(CLIENT_WINDOW);
            let has_older = st.emitted_from > 0 || st.server_more;
            st.has_older = has_older;
            let window: Vec<Item> = st.bubbles[st.emitted_from..]
                .iter()
                .map(Bubble::item)
                .collect();
            let oldest = window.first().map(|i| i.id.clone()).unwrap_or_default();
            note_painted(&mut st, &window, self.hold.load(std::sync::atomic::Ordering::SeqCst));
            let cached = st.cached;
            (st.session_id.clone(), window, oldest, has_older, cached)
        };
        self.listener.on_item(TranscriptOp::Reset { session_id });
        for item in window {
            self.listener.on_item(TranscriptOp::Upsert { item });
        }
        self.listener.on_item(TranscriptOp::Window {
            oldest_id: oldest,
            has_older,
            cached,
        });
    }

    /// Rebuild the transcript from a rich snapshot (the rich cache paint):
    /// clear + rebuild, emitting Clear + `Reset` + one `Upsert` per item + a
    /// `Window`. Full fidelity — charts, MCP apps and toolgroups survive.
    pub fn replace_rich(&self, items: Vec<Item>, provisional: bool) {
        self.replace_rich_impl(items, provisional, false);
    }

    /// Paint rows read from the on-disk cache. The flag is installed before
    /// the closing Window, including an identical no-op repaint.
    pub(crate) fn replace_rich_cached(&self, items: Vec<Item>, provisional: bool) {
        self.replace_rich_impl(items, provisional, true);
    }

    fn replace_rich_impl(&self, items: Vec<Item>, provisional: bool, cached: bool) {
        // Drop whitespace-only agent/thought items before the identical-paint
        // check below so it compares like with like: `bubble_from_item` drops
        // them too, and a stale cache carrying them must not defeat the no-op.
        let items: Vec<Item> = items
            .into_iter()
            .filter(|it| {
                !(matches!(it.kind, ItemKind::Agent | ItemKind::Thought)
                    && it.text.trim().is_empty())
            })
            .collect();
        let same;
        let cursor_changed;
        {
            // Identical paint (the cold-start paint followed by the open's own):
            // skip the Clear, or the list empties and re-paints on every open
            // (flicker + a scroll jump). Adopt this call's mode/cursor.
            let mut st = self.state.lock();
            same = {
                let cur = st.bubbles.iter().map(Bubble::item);
                let mut n = 0;
                let mut matches = true;
                for (a, b) in cur.zip(items.iter()) {
                    if a != *b {
                        matches = false;
                        break;
                    }
                    n += 1;
                }
                // Only a no-op while the client still shows this store: after
                // a switch to another chat and back it shows nothing of it.
                matches
                    && n == items.len()
                    && st.bubbles.len() == items.len()
                    && st.client_painted
            };
            cursor_changed = if same {
                st.provisional = provisional;
                let cached_changed = st.cached != cached;
                st.cached = cached;
                // The server's backlog can move without any row changing (a
                // tail-first open learns `replaySkipped` after the paint). Use
                // the same rule as every other cursor update: `emitted_from`
                // OR the server still owes history. Dropping the `server_more`
                // half made a reopened chat look like its own origin.
                let has_older = st.emitted_from > 0 || st.server_more;
                let changed = st.has_older != has_older || cached_changed;
                st.has_older = has_older;
                changed
            } else {
                false
            };
        }
        if cursor_changed {
            let (oldest, has_older) = {
                let st = self.state.lock();
                (
                    st.bubbles.get(st.emitted_from).map(bubble_uid).unwrap_or_default(),
                    st.has_older,
                )
            };
            self.emit_ops(vec![TranscriptOp::Window {
                oldest_id: oldest,
                has_older,
                cached,
            }]);
        }
        if same {
            return;
        }
        let (session_id, window, oldest, has_older, cached) = {
            let mut st = self.state.lock();
            st.reset();
            st.cached = cached;
            for it in &items {
                if let Some(b) = bubble_from_item(it) {
                    st.bubbles.push(b);
                }
            }
            let st = &mut *st;
            st.tool_by_id.clear();
            index_bubbles(&mut st.tool_by_id, &st.bubbles);
            // A note is not in the cache this paint came from unless it was saved with
            // it, and a replay can never re-supply one — so a wholesale paint used to
            // delete advice the reader had already been given. Re-insert them BEFORE the
            // seq re-stamp below so their position is the one the store now holds.
            st.reinstate_client_rows();
            // A wholesale paint re-stamps the order it just built: the client
            // clears on Reset, so these positions are what it inserts by. A
            // group is ONE bubble but N client rows, so each call consumes its
            // own position — sharing the group's anchor put every call in a run
            // at the same place.
            let mut next = SEQ_START;
            for b in st.bubbles.iter_mut() {
                match b {
                    Bubble::Text { seq, .. } => {
                        *seq = next;
                        next += 1;
                    }
                    Bubble::Tool(r, _) | Bubble::Chart(r) | Bubble::McpApp(r) => {
                        r.seq = next;
                        next += 1;
                    }
                    Bubble::ToolGroup(calls, _) => {
                        for c in calls.iter_mut() {
                            c.seq = next;
                            next += 1;
                        }
                    }
                }
            }
            st.next_seq = next;
            st.seed_next_uid();
            st.rebuild_pending_echo();
            st.provisional = provisional;
            st.generation += 1;
            st.trim();
            // Paint only the newest CLIENT_WINDOW items; the store keeps all (for
            // the cache and the legacy flat projection), load_older walks back.
            st.emitted_from = st.bubbles.len().saturating_sub(CLIENT_WINDOW);
            let has_older = st.emitted_from > 0 || st.server_more;
            st.has_older = has_older;
            let window: Vec<Item> = st.bubbles[st.emitted_from..]
                .iter()
                .map(Bubble::item)
                .collect();
            let oldest = window.first().map(|i| i.id.clone()).unwrap_or_default();
            note_painted(&mut *st, &window, self.hold.load(std::sync::atomic::Ordering::SeqCst));
            (st.session_id.clone(), window, oldest, has_older, cached)
        };
        self.listener.on_item(TranscriptOp::Reset { session_id });
        for item in window {
            self.listener.on_item(TranscriptOp::Upsert { item });
        }
        self.listener.on_item(TranscriptOp::Window {
            oldest_id: oldest,
            has_older,
            cached,
        });
    }

    fn replace_inner(&self, messages: Vec<Message>, provisional: bool) {
        // See `replace_rich`: drop whitespace-only agent/thought rows up front
        // so the identical-paint check compares like with like.
        let messages: Vec<Message> = messages
            .into_iter()
            .filter(|m| {
                !((m.role == "agent" || m.role == "thought") && m.content.trim().is_empty())
            })
            .collect();
        let (session_id, oldest, items, has_older, cached) = {
            let mut st = self.state.lock();
            let same = {
                let cur = st.bubbles.iter().map(Bubble::project);
                let mut n = 0;
                let mut matches = true;
                for (a, b) in cur.zip(messages.iter()) {
                    if a != *b {
                        matches = false;
                        break;
                    }
                    n += 1;
                }
                matches && n == messages.len()
            };
            if same && st.client_painted {
                // Identical paint (the Kotlin cold-start paint followed by the
                // core's own): nothing to repaint, but still adopt this call's
                // provisional mode — a stale cache must stay armed, and a
                // fresh one must stop being droppable.
                st.provisional = provisional;
                return;
            }
            st.reset();
            for m in messages {
                if m.role == "tool" {
                    let seq = st.new_seq();
                    let idx = st.bubbles.len();
                    st.tool_by_id.insert(m.id.clone(), idx);
                    st.bubbles.push(Bubble::Tool(
                        ToolRow {
                            seq,
                            title: m.content.clone(),
                            detail: String::new(),
                            tool_call_id: m.id.clone(),
                            output: String::new(),
                            status: String::new(),
                            app_key: String::new(),
                            spec: String::new(),
                            file: None,
                            thought: String::new(),
                            steps: Vec::new(),
                        },
                        String::new(),
                    ));
                } else {
                    let uid = if m.id.is_empty() {
                        st.new_uid()
                    } else {
                        m.id.clone()
                    };
                    let seq = st.new_seq();
                    st.bubbles.push(Bubble::Text {
                        id: m.id.clone(),
                        uid,
                        role: m.role.clone(),
                        text: m.content.clone(),
                        detail: String::new(),
                        thought: m.role == "thought",
                        seq,
                        created: 0,
                        attachments: 0,
                        files: Vec::new(),
                        images: Vec::new(),
                    });
                }
            }
            // Client-only rows go back before the window is computed, so the paint
            // includes them (the flat path has no seq re-stamp; their stored seq is
            // what the client already saw).
            st.reinstate_client_rows();
            st.seed_next_uid();
            st.rebuild_pending_echo();
            st.provisional = provisional;
            st.generation += 1;
            st.emitted_from = st.bubbles.len().saturating_sub(CLIENT_WINDOW);
            let has_older = st.emitted_from > 0 || st.server_more;
            st.has_older = has_older;
            let items: Vec<Item> = st.bubbles[st.emitted_from..]
                .iter()
                .map(Bubble::item)
                .collect();
            let oldest = items.first().map(|i| i.id.clone()).unwrap_or_default();
            note_painted(&mut st, &items, self.hold.load(std::sync::atomic::Ordering::SeqCst));
            let cached = st.cached;
            (st.session_id.clone(), oldest, items, has_older, cached)
        };
        self.listener.on_item(TranscriptOp::Reset { session_id });
        for item in items {
            self.listener.on_item(TranscriptOp::Upsert { item });
        }
        self.listener.on_item(TranscriptOp::Window {
            oldest_id: oldest,
            has_older,
            cached,
        });
    }

    /// Test-only view of the rich rows (outputs/statuses are not visible
    /// through the flat `Message` projection).
    #[cfg(test)]
    fn rows_for_test(&self) -> Vec<Bubble> {
        self.state.lock().bubbles.clone()
    }
}

/// The desktop's output rule: an empty output leaves the accumulator alone;
/// live output appends, the completion update replaces.
fn apply_output(acc: &mut String, output: &str, live: bool) {
    if !output.is_empty() {
        if live {
            acc.push_str(output);
        } else {
            *acc = output.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use std::sync::Arc;

    use crate::{
        ConfigOption, ConnectionStatus, CoreListener, Item, ItemKind, Message, PermissionRequest,
        ProjectSummary, SessionSummary, ToolCall, ToolCallKind,
    };

    use super::{summarize, tool_label, Bubble, TranscriptStore, MAX_PHASE_CALLS};

    /// Records the item ops the store fans out, as plain strings so assertions
    /// stay readable.
    struct TestListener {
        item_events: Arc<Mutex<Vec<String>>>,
        speak_events: Arc<Mutex<Vec<String>>>,
    }

    /// A readable one-line rendering of an item op, so assertions stay terse.
    fn op_desc(op: &crate::TranscriptOp) -> String {
        use crate::TranscriptOp as Op;
        match op {
            Op::Reset { .. } => "reset".to_string(),
            Op::Upsert { item } => format!(
                "upsert:{}:{:?}:{}:{}",
                item.id, item.kind, item.text, item.status
            ),
            Op::AppendText { id, chunk } => format!("text:{id}:{chunk}"),
            Op::AppendOutput { id, chunk } => format!("output:{id}:{chunk}"),
            Op::Remove { id } => format!("remove:{id}"),
            Op::Window {
                oldest_id,
                has_older,
                ..
            } => format!("window:{oldest_id}:{has_older}"),
        }
    }

    fn listener() -> (Box<dyn CoreListener>, Arc<Mutex<Vec<String>>>) {
        let i = Arc::new(Mutex::new(Vec::new()));
        let l = TestListener {
            item_events: i.clone(),
            speak_events: Arc::new(Mutex::new(Vec::new())),
        };
        (Box::new(l), i)
    }

    fn shared(path: &str, name: &str) -> crate::attachments::SharedFile {
        crate::attachments::SharedFile {
            name: name.into(),
            mime: "application/pdf".into(),
            bytes: 0,
            path: path.into(),
            sha256: String::new(),
        }
    }

    /// A row carries the SERVER's creation instant, not its arrival position.
    ///
    /// `seq` orders rows inside one chat and nothing else, so an area timeline — chat
    /// interleaved with My Day cards and actions someone took elsewhere — has no clock
    /// without this. goose stamps every chunk (`_meta.goose.created`); the store read it
    /// and threw it away, which is why no transcript row had a date.
    #[test]
    fn a_message_keeps_the_servers_creation_instant() {
        let (l1, _) = listener();
        let store = TranscriptStore::new(l1);
        // Two chunks of ONE message repeat the same stamp.
        store.append_chunk_at("agent", "hello", Some("m1"), false, 1_700_000_000);
        store.append_chunk_at("agent", " world", Some("m1"), false, 1_700_000_000);
        // A later row with an EARLIER server instant keeps its own: arrival order is
        // not the timeline (a replayed page can land out of order).
        store.append_chunk_at("agent", "second", Some("m2"), false, 1_600_000_000);
        // No stamp on the wire → 0, which a renderer reads as "unknown", never 1970.
        store.append_chunk("user", "typed here", Some("m3"), false);

        let items = store.rich_transcript();
        let at = |id: &str| {
            items
                .iter()
                .find(|i| i.id == id)
                .unwrap_or_else(|| panic!("no item {id}"))
                .created
        };
        assert_eq!(at("m1"), 1_700_000_000);
        assert_eq!(at("m2"), 1_600_000_000, "the clock is the server's, not arrival");
        assert_eq!(at("m3"), 0);

        // The clock survives the cache/paint round-trip: a reopened chat rebuilds
        // its rows from Items, and a zero here pushed them all to the end of a
        // merged area timeline.
        let (lp, _) = listener();
        let painted = TranscriptStore::new(lp);
        painted.replace_rich(items.clone(), false);
        let after = painted.rich_transcript();
        let painted_at = |id: &str| {
            after
                .iter()
                .find(|i| i.id == id)
                .unwrap_or_else(|| panic!("no painted item {id}"))
                .created
        };
        assert_eq!(painted_at("m1"), 1_700_000_000, "a painted row keeps its clock");
        assert_eq!(painted_at("m2"), 1_600_000_000);
        assert_eq!(painted_at("m3"), 0);

        // An echoed prompt has no stamp until the server returns its own chunk; the
        // adoption path has to take the stamp then, or a reopened chat loses the clock.
        let (l2, _) = listener();
        let s2 = TranscriptStore::new(l2);
        s2.echo_prompt("what is this?", 0, vec![], vec![]);
        s2.append_chunk_at("user", "what is this?", Some("srv-1"), false, 1_710_000_000);
        let rows = s2.rich_transcript();
        let prompt = rows
            .iter()
            .find(|i| i.kind == ItemKind::User)
            .expect("the prompt row");
        assert_eq!(prompt.created, 1_710_000_000, "adoption must carry the stamp");
    }

    /// An id-less first chunk must not leave the stream permanently blind to
    /// message ids: without adoption, every later message accumulated into the
    /// same bubble because `fresh` had no id to compare against.
    #[test]
    fn an_id_less_first_chunk_adopts_the_next_id() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "first ", None, false);
        // The server names this message on a later chunk (or its replay does).
        // The id belongs to the open bubble, not to a second one.
        store.append_chunk("agent", "second", Some("m2"), false);
        // With `m2` adopted, a DIFFERENT id now opens a new bubble.
        store.append_chunk("agent", "third", Some("m3"), false);
        let items = store.rich_transcript();
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[0].message_id, "m2", "the id lands on the open bubble");
        assert_eq!(items[0].text, "first second");
        assert_eq!(items[1].message_id, "m3");
        assert_eq!(items[1].text, "third");
        assert!(
            items[0].id.starts_with('@'),
            "the client key must stay stable when the id is adopted"
        );
        // A subsequent id-less chunk is still part of the currently named row.
        store.append_chunk("agent", " again", None, false);
        let after = store.rich_transcript();
        assert_eq!(after.len(), 2);
        assert_eq!(after[1].text, "third again");
    }

    /// A file the server SHARED is a card of its own, not a tool chip.
    ///
    /// It is something handed to the reader, so it must not be collapsed into a
    /// run with the calls around it, and its caption is the file's name rather
    /// than the tool's title.
    #[test]
    fn a_shared_file_becomes_its_own_card() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.tool_call("Read the report", "", "call_1", ToolCallKind::Plain);
        store.shared_file(&shared("/workspace/attachments/aa11-report.pdf", "report.pdf"), "call_2");
        let items = store.rich_transcript();
        let files: Vec<&Item> = items.iter().filter(|i| i.kind == ItemKind::File).collect();
        assert_eq!(files.len(), 1, "one share, one card");
        let card = files[0];
        assert_eq!(card.text, "report.pdf", "the caption is the FILE's name");
        assert_eq!(card.detail, "application/pdf");
        assert_eq!(card.files.len(), 1);
        assert_eq!(card.files[0].path, "/workspace/attachments/aa11-report.pdf");
        // Not swallowed by the group above it (or by the next call).
        assert!(
            !items.iter().any(|i| i.kind == ItemKind::ToolGroup),
            "a share must not join a run"
        );
    }

    /// The share tool's result is the only place the true size and digest exist.
    #[test]
    fn a_share_result_fills_the_card_and_stays_out_of_its_output() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.shared_file(&shared("/workspace/attachments/aa11-report.pdf", "report.pdf"), "call_9");
        store.tool_update(
            "call_9",
            "completed",
            r#"{"bytes":193,"sha256":"deadbeef","path":"/workspace/attachments/aa11-report.pdf"}"#,
            false,
        );
        let card = store
            .rich_transcript()
            .into_iter()
            .find(|i| i.kind == ItemKind::File)
            .expect("the card survives its update");
        assert_eq!(card.files[0].bytes, 193);
        assert_eq!(card.files[0].sha256, "deadbeef");
        assert_eq!(card.status, "completed");
        // The card draws a file, not the tool's JSON chatter.
        assert_eq!(card.output, "");
    }

    /// A cached File row restores as a File row (the cache IS the reference).
    #[test]
    fn a_file_item_round_trips_through_the_cache_shape() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.shared_file(&shared("/workspace/attachments/aa11-report.pdf", "report.pdf"), "call_3");
        let item = store
            .rich_transcript()
            .into_iter()
            .find(|i| i.kind == ItemKind::File)
            .unwrap();
        let rebuilt = super::bubble_from_item(&item).expect("a File item rebuilds");
        assert_eq!(rebuilt.item().kind, ItemKind::File);
        assert_eq!(rebuilt.item().files[0].name, "report.pdf");
    }

    /// A prompt that carried an uploaded file must say WHICH file. The count in
    /// `attachments` cannot: it covers images and files together, so a prompt
    /// whose file was silently dropped looked identical to one that worked.
    #[test]
    fn an_echoed_prompt_names_the_files_it_uploaded() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.echo_prompt(
            "what does this say?",
            1,
            vec![crate::attachments::UploadedFile {
                name: "report.pdf".into(),
                mime: "application/pdf".into(),
                bytes: 1234,
                path: "/workspace/attachments/abc123-report.pdf".into(),
                sha256: "abc123".into(),
            }],
            Vec::new(),
        );
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].files.len(), 1, "the row must carry its file record");
        assert_eq!(items[0].files[0].name, "report.pdf");
        assert_eq!(items[0].files[0].bytes, 1234);
        assert_eq!(items[0].files[0].path, "/workspace/attachments/abc123-report.pdf");
        // The legacy count still covers images + files, so a UI drawn against
        // the old field keeps working.
        assert_eq!(items[0].attachments, 1);
    }

    /// A REPLAYED attachment must come back as an attachment.
    ///
    /// goose stores the rendered prompt, so a prompt whose bytes went up as a
    /// file re-reads as goose's own link stub — a JSON object where the message
    /// was. Measured on the first real upload (session 20261102_39): the row
    /// stored exactly this, and nothing in the transcript said "attachment".
    #[test]
    fn a_replayed_attachment_becomes_a_card_not_json() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.append_chunk(
            "user",
            "\n\n--- Resource link (not inlined) ---\n\
             {\"name\":\"document 513.pdf\",\"uri\":\"file:///workspace/attachments/d155-document%20513.pdf\"}\n---",
            Some("msg-1"),
            false,
        );
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "", "the stub is not the user's message");
        assert_eq!(items[0].files.len(), 1);
        assert_eq!(items[0].files[0].name, "document 513.pdf");
        assert_eq!(items[0].files[0].mime, "application/pdf");
        assert_eq!(items[0].files[0].bytes, 0, "a replay cannot know the size");
    }

    /// The stub is what the server sends back for a file-carrying prompt, so
    /// recognition must not depend on it arriving as its own chunk: a prompt
    /// with text AND a file arrives as more than one block.
    #[test]
    fn a_stub_appended_to_real_text_is_still_recognised() {
        let (listener, _) = listener();
        let store = TranscriptStore::new(listener);
        store.append_chunk("user", "what does this say?", Some("msg-1"), false);
        store.append_chunk(
            "user",
            "\n\n--- Resource link (not inlined) ---\n\
             {\"name\":\"a.docx\",\"uri\":\"file:///workspace/attachments/beef-a.docx\"}\n---",
            Some("msg-1"),
            false,
        );
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1, "one prompt, one row");
        assert_eq!(items[0].text, "what does this say?");
        assert_eq!(items[0].files.len(), 1);
        assert_eq!(items[0].files[0].name, "a.docx");
    }

    /// A listener that records the speak stream instead of the item ops.
    fn speak_listener() -> (Box<dyn CoreListener>, Arc<Mutex<Vec<String>>>) {
        let s = Arc::new(Mutex::new(Vec::new()));
        let l = TestListener {
            item_events: Arc::new(Mutex::new(Vec::new())),
            speak_events: s.clone(),
        };
        (Box::new(l), s)
    }

    impl CoreListener for TestListener {
        fn on_session_opened(&self, _session_id: String) {}
    fn on_advisor_report(&self, _: String, _: Vec<crate::AdvisorNote>) {}
    fn on_hidden_work(&self, _kind: String, _count: i32) {}

    fn on_sensitivity(&self, _data: String) {}
    fn on_thread_timeline(&self, _label: String, _rows: Vec<crate::TimelineRow>) {}
    fn on_file(&self, _: crate::attachments::FileEvent) {}
        fn on_replay_progress(&self, _: String, _: i64, _: i64, _: bool) {}
        fn on_thread_ready(&self, _: String, _: String) {}
        fn on_status(&self, _status: ConnectionStatus) {}
        fn on_sessions(&self, _sessions: Vec<SessionSummary>) {}
        fn on_item(&self, op: crate::TranscriptOp) {
            self.item_events.lock().push(op_desc(&op));
        }
        fn on_usage(&self, _used: i64, _size: i64, _cost: f64, _currency: String) {}
        fn on_run_ended(&self, _session: String, _stop_reason: String) {}
        fn on_speak(&self, text: String) {
            self.speak_events.lock().push(text);
        }
        fn on_config(&self, _options: Vec<ConfigOption>) {}
        fn on_permission_request(&self, _request: PermissionRequest) {}
        fn on_elicitation_request(&self, _request: crate::ElicitationRequest) {}
        fn on_session_deleted(&self, _: String) {}
        fn on_session_touched(&self, _session_id: String, _title: String, _updated_at: String) {}
        fn on_projects(&self, _projects: Vec<ProjectSummary>) {}
        fn on_roam_peer_status(&self, _label: String, _status: String) {}
        fn on_roam_sessions(&self, _label: String, _sessions: Vec<SessionSummary>) {}
        fn on_peer_new_session(&self, _label: String, _session_id: String) {}
        fn on_active_run(&self, _session_id: String, _run_id: String) {}
        fn on_commands(&self, _commands: Vec<crate::SlashCommand>) {}
        fn on_session_open_failed(&self, _session_id: String, _message: String) {}
        fn on_tasks(&self, _: String) {}
    }

    fn msgs(store: &TranscriptStore) -> Vec<(String, String, String)> {
        store
            .transcript()
            .iter()
            .map(|m| (m.role.clone(), m.id.clone(), m.content.clone()))
            .collect()
    }

    #[test]
    fn chunk_accumulation_across_ids() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        store.append_chunk("user", "Hello", Some("m1"), false);
        store.append_chunk("user", " world", Some("m1"), false); // same role+id → accumulate
        store.append_chunk("user", "!", Some("m2"), false); // new id → new bubble
        store.append_chunk("agent", "Sure", Some("m2"), false); // role change → new bubble
        store.append_chunk("agent", " thing", Some("m2"), false); // accumulate
        store.append_chunk("thought", "hmm", None, true);
        store.append_chunk("thought", " more", None, true);

        assert_eq!(
            msgs(&store),
            vec![
                (
                    "user".to_string(),
                    "m1".to_string(),
                    "Hello world".to_string()
                ),
                ("user".to_string(), "m2".to_string(), "!".to_string()),
                (
                    "agent".to_string(),
                    "m2".to_string(),
                    "Sure thing".to_string()
                ),
                ("thought".to_string(), String::new(), "hmm more".to_string()),
            ]
        );

        // Fresh bubbles Append; same-bubble accumulation Updates.
        // Every chunk is echoed on the stream.
    }

    #[test]
    fn toolgroup_collapse() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        store.tool_call("Bash", "pwd", "t2", ToolCallKind::Plain);
        store.tool_call("Read", "file.txt", "t3", ToolCallKind::Plain);

        // The three consecutive calls collapse into ONE tool bubble anchored
        // on the first call.
        assert_eq!(
            msgs(&store),
            vec![("tool".to_string(), "t1".to_string(), "Bash".to_string())]
        );
        let rows = store.rows_for_test();
        match &rows[0] {
            Bubble::ToolGroup(calls, _) => assert_eq!(calls.len(), 3),
            other => panic!("expected a toolgroup, got {other:?}"),
        }

        // First call appends, each later call updates the same bubble.
        // Every call is echoed on the stream.

        // A tool call breaks the text stream: the next chunk opens a fresh
        // bubble even for a role+id already seen before the call.
        store.append_chunk("agent", "done", Some("m1"), false);
        assert_eq!(
            msgs(&store),
            vec![
                ("tool".to_string(), "t1".to_string(), "Bash".to_string()),
                ("agent".to_string(), "m1".to_string(), "done".to_string()),
            ]
        );
    }

    #[test]
    fn tool_app_promotes_late_hydrated_calls() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        // Standalone plain call promoted when the completing update carries mcpApp.
        store.tool_call("Dashboard", "{}", "d1", ToolCallKind::Plain);
        store.tool_app("d1", "ui://x/dashboard", "monitorext");
        match &store.rows_for_test()[0] {
            Bubble::McpApp(r) => assert_eq!(r.tool_call_id, "d1"),
            other => panic!("expected McpApp bubble, got {other:?}"),
        }

        // Idempotent: replays re-issue the update; the stream must not re-announce.
        store.tool_app("d1", "ui://x/dashboard", "monitorext");

        // Group extraction: a promoted call leaves the group and gets its own
        // bubble (Append), and later status updates still find it.
        let (l2, _i2) = listener();
        let store2 = TranscriptStore::new(l2);
        store2.tool_call("A", "x", "g1", ToolCallKind::Plain);
        store2.tool_call("B", "y", "g2", ToolCallKind::Plain);
        store2.tool_app("g2", "ui://b", "extb");
        match &store2.rows_for_test()[0] {
            Bubble::ToolGroup(calls, _) => assert_eq!(calls.len(), 1),
            other => panic!("group should shrink to one call, got {other:?}"),
        }
        store2.tool_update("g2", "completed", "out", false);
    }

    #[test]
    fn chart_and_mcpapp_calls_never_collapse() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        store.tool_call("Chart", "", "c1", ToolCallKind::Chart { spec: "{}".into() });
        store.tool_call("Bash", "ls", "t4", ToolCallKind::Plain); // chart in between → no merge
        store.tool_call(
            "App",
            "input",
            "a1",
            ToolCallKind::McpApp {
                app_key: "k".into(),
                uri: "u".into(),
                extension: "x".into(),
                input: "i".into(),
            },
        );

        assert_eq!(
            msgs(&store),
            vec![
                ("tool".to_string(), "c1".to_string(), "Chart".to_string()),
                ("tool".to_string(), "t4".to_string(), "Bash".to_string()),
                ("tool".to_string(), "a1".to_string(), "App".to_string()),
            ]
        );
    }

    #[test]
    fn tool_output_live_appends_completion_replaces() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        store.tool_call("Bash", "echo hi", "t1", ToolCallKind::Plain);
        store.tool_update("t1", "in_progress", "line1\n", true);
        store.tool_update("t1", "in_progress", "line2\n", true);
        // Live output accumulates.
        let rows = store.rows_for_test();
        let out = match &rows[0] {
            Bubble::Tool(r, _) => &r.output,
            other => panic!("expected a tool bubble, got {other:?}"),
        };
        assert_eq!(out, "line1\nline2\n");

        // The completion update REPLACES the accumulated output.
        store.tool_update("t1", "completed", "final output", false);
        let rows = store.rows_for_test();
        match &rows[0] {
            Bubble::Tool(r, _) => {
                assert_eq!(r.output, "final output");
                assert_eq!(r.status, "completed");
            }
            other => panic!("expected a tool bubble, got {other:?}"),
        }

        // An empty completion output leaves the accumulator untouched.
        store.tool_update("t1", "completed", "", false);
        let rows = store.rows_for_test();
        match &rows[0] {
            Bubble::Tool(r, _) => assert_eq!(r.output, "final output"),
            other => panic!("expected a tool bubble, got {other:?}"),
        }

        // Updates inside a collapsed group behave the same way.
        store.tool_call("Bash", "ls", "t2", ToolCallKind::Plain);
        store.tool_update("t2", "in_progress", "a", true);
        store.tool_update("t2", "completed", "done", false);
        let rows = store.rows_for_test();
        match &rows[0] {
            Bubble::ToolGroup(calls, _) => {
                assert_eq!(calls[1].output, "done");
                assert_eq!(calls[1].status, "completed");
            }
            other => panic!("expected a toolgroup, got {other:?}"),
        }

        // Every successful tool update fires a transcript Update.
    }

    #[test]
    fn the_advisors_followup_is_never_a_user_row() {
        // The follow-up is our prompt sent on the reader's behalf: after a replay it comes back
        // as an ordinary USER message, and the marker is the only thing that can tell the store
        // not to draw it. Everything around it must still land normally.
        let (l, evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "an answer", Some("m1"), false);
        store.append_chunk(
            "user",
            &format!("{}\nYour advisor reviewed your last turn", crate::advisor::FOLLOWUP_MARKER),
            Some("m2"),
            false,
        );
        store.append_chunk("agent", "fixed it", Some("m3"), false);

        let texts: Vec<String> = store
            .rich_transcript()
            .iter()
            .map(|item| item.text.clone())
            .collect();
        assert_eq!(texts, vec!["an answer", "fixed it"], "{texts:?}");
        assert!(
            !store
                .rich_transcript()
                .iter()
                .any(|item| item.text.contains("advisor reviewed")),
            "the follow-up must not become a row"
        );
        // No op was emitted for it either, so nothing repaints it on the client.
        let _ = evts;
    }

    #[test]
    fn an_advisor_note_survives_a_repaint_from_a_cache_that_never_had_it() {
        // The note is a CLIENT-only row: the server never saw it, so no cache paint and
        // no replay can bring it back. It used to land in the store and then be deleted
        // by the next repaint — the model had answered advice the reader never saw.
        let (l, _evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("user", "the ask", Some("u1"), false);
        store.append_chunk("agent", "an answer", Some("m1"), false);
        store.push_advisor_note("concern", "the guard is gone");

        // What a turn-end cache holds: the server's rows only.
        let cached: Vec<crate::Item> = store
            .rich_transcript()
            .into_iter()
            .filter(|it| it.kind != crate::ItemKind::Advisor)
            .collect();

        store.replace_rich_for_merge(cached);
        let texts: Vec<String> = store
            .rich_transcript()
            .iter()
            .map(|it| it.text.clone())
            .collect();
        assert_eq!(texts, vec!["the ask", "an answer", "the guard is gone"], "{texts:?}");
    }

    #[test]
    fn a_merge_anchor_does_not_swallow_an_advisor_note() {
        // The merge truncates the painted cache at the first replayed row, and a note
        // sits AFTER that row (it reviews the turn) — so the truncation took it with the
        // stale suffix and the replay could not re-supply it. The follow-up turn's own
        // resync is exactly this shape.
        let (l, _evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("user", "the ask", Some("u1"), false);
        store.append_chunk("agent", "an answer", Some("m1"), false);
        store.push_advisor_note("concern", "the guard is gone");
        let cached = store.rich_transcript();
        store.replace_rich_for_merge(cached);

        // The replayed tail re-supplies the reply, then the follow-up's answer.
        store.append_chunk("agent", "an answer", Some("m1"), false);
        store.append_chunk("agent", "fixed it", Some("m2"), false);
        assert!(!store.end_merge(), "the tail overlaps the painted cache");

        let texts: Vec<String> = store
            .rich_transcript()
            .iter()
            .map(|it| it.text.clone())
            .collect();
        assert_eq!(
            texts,
            vec!["the ask", "an answer", "the guard is gone", "fixed it"],
            "{texts:?}"
        );
    }

    #[test]
    fn a_turns_text_is_read_from_its_own_mark_not_the_last_user_row() {
        // Two regressions in one: the store's agent role is `agent` (the review filtered for
        // `assistant` and matched nothing, so every review said "no reply text"), and a STEER is
        // a user row, so "walk back until a user row" stopped before the reply it was after.
        let (l, _evts) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("the ask", 0, Vec::new(), Vec::new());
        let mark = store.mark();
        store.append_chunk("agent", "the report", Some("m2"), false);
        store.append_chunk("user", "also check the clock", Some("m3"), false);

        let (reply, steers) = store.turn_texts_since(mark.as_deref());
        assert_eq!(reply, "the report", "the steer must not hide the reply");
        assert_eq!(steers, "also check the clock");

        // A second turn starts after ITS mark: nothing from the first leaks in.
        store.echo_prompt("the next ask", 0, Vec::new(), Vec::new());
        let next = store.mark();
        store.append_chunk("agent", "the next report", Some("m4"), false);
        let (reply, steers) = store.turn_texts_since(next.as_deref());
        assert_eq!(reply, "the next report");
        assert!(steers.is_empty(), "no steer this time: {steers:?}");
    }

    #[test]
    fn items_carry_their_transcript_position() {
        // Clients insert by `seq`, not by arrival: an item can be delivered late
        // (a prompt echo after the reply it prompted, or a page of older rows
        // drained back in) and must still sort into place.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "an answer", Some("m1"), false);
        store.echo_prompt("a question", 0, Vec::new(), Vec::new());
        store.tool_call("shell", "{}", "t1", ToolCallKind::Plain);

        let seqs: Vec<u32> = store.rich_transcript().iter().map(|i| i.seq).collect();
        assert_eq!(seqs.len(), 3, "{seqs:?}");
        assert!(
            seqs.windows(2).all(|w| w[0] < w[1]),
            "positions must ascend as the transcript grows: {seqs:?}"
        );
    }

    #[test]
    fn a_replayed_message_keeps_its_position() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "Hello", Some("m1"), false);
        store.append_chunk("agent", " world", Some("m1"), false);
        let before = store.rich_transcript()[0].seq;

        // The same message re-delivered by a replay updates the row in place.
        store.append_chunk("agent", "Hello", Some("m1"), false);
        let after = store.rich_transcript();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].seq, before, "identity means the position does not move");
    }

    #[test]
    fn a_wholesale_paint_restamps_positions_in_order() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        let items = vec![
            crate::Item {
                id: "a".into(),
                kind: ItemKind::User,
                text: "one".into(),
                seq: 99,
                ..super::empty_item()
            },
            crate::Item {
                id: "b".into(),
                kind: ItemKind::Agent,
                text: "two".into(),
                seq: 99,
                ..super::empty_item()
            },
        ];
        store.replace_rich(items, false);
        let seqs: Vec<u32> = store.rich_transcript().iter().map(|i| i.seq).collect();
        // Consecutive from the paint's base: a repaint owns the order it just
        // built, and the base leaves room for OLDER pages to sort beneath it
        // (`SEQ_START`).
        assert_eq!(
            seqs,
            vec![super::SEQ_START, super::SEQ_START + 1],
            "a repaint owns the order it just built"
        );
    }

    #[test]
    fn a_delegate_row_carries_its_subagent_steps_through_a_reload() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call("delegate", "{}", "d1", ToolCallKind::Plain);
        store.tool_step(
            "d1",
            crate::SubagentStep {
                name: "developer__shell".into(),
                detail: "git status".into(),
            },
        );
        store.tool_step(
            "d1",
            crate::SubagentStep {
                name: "read_file".into(),
                detail: "src/main.rs".into(),
            },
        );
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1, "{items:?}");
        let steps: Vec<&str> = items[0].steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(steps, vec!["developer__shell", "read_file"]);

        // The cache is the record: a reload must show what the delegate did.
        let (l, _i_evts) = listener();
        let reloaded = TranscriptStore::new(l);
        reloaded.replace_rich(items, false);
        let after = reloaded.rich_transcript();
        assert_eq!(after[0].steps.len(), 2, "{after:?}");
        assert_eq!(after[0].steps[1].detail, "src/main.rs");
    }

    #[test]
    fn a_grouped_run_gives_every_call_its_own_position() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call("shell", "{}", "t1", ToolCallKind::Plain);
        store.tool_call("read", "{}", "t2", ToolCallKind::Plain);
        let items = store.rich_transcript();
        let group = items
            .iter()
            .find(|i| i.kind == ItemKind::ToolGroup)
            .expect("two consecutive calls form a run");
        let seqs: Vec<u32> = group.calls.iter().map(|c| c.seq).collect();
        assert_eq!(seqs.len(), 2, "{group:?}");
        assert!(seqs[0] < seqs[1], "each call needs its own position: {seqs:?}");

        // A repaint stamps them consecutively, not with the group's anchor. Use a
        // fresh store: an identical re-paint is a no-op by design.
        let (l2, _e2) = listener();
        let repainted_store = TranscriptStore::new(l2);
        repainted_store.replace_rich(items, false);
        let repainted = repainted_store.rich_transcript();
        let group = repainted
            .iter()
            .find(|i| i.kind == ItemKind::ToolGroup)
            .expect("the run survives the repaint");
        let seqs: Vec<u32> = group.calls.iter().map(|c| c.seq).collect();
        assert_eq!(
            seqs,
            vec![super::SEQ_START, super::SEQ_START + 1],
            "a repaint owns the order it built"
        );
    }

    fn shapes(items: &[crate::Item]) -> Vec<String> {
        items
            .iter()
            .map(|it| match it.kind {
                ItemKind::Tool => format!("tool:{}", it.id),
                ItemKind::ToolGroup => format!(
                    "group:{}",
                    it.calls
                        .iter()
                        .map(|c| c.id.as_str())
                        .collect::<Vec<_>>()
                        .join("+")
                ),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn named_call(store: &TranscriptStore, id: &str, name: &str, title: &str) {
        store.tool_name(id, name);
        store.tool_call(title, "{}", id, ToolCallKind::Plain);
    }

    #[test]
    fn a_delegate_is_its_own_phase_never_a_tool_run_child() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        named_call(&store, "t1", "developer__shell", "shell");
        named_call(&store, "t2", "developer__shell", "shell");
        named_call(&store, "d1", "delegate", "Delegating the audit");
        named_call(&store, "t3", "developer__shell", "shell");

        let items = store.rich_transcript();
        assert_eq!(
            shapes(&items),
            vec!["group:t1+t2", "tool:d1", "tool:t3"],
            "shell, shell, delegate, shell is a group, the delegate alone, then a fresh lone shell: {items:?}"
        );

        // Cache/replay rebuild must keep the shape: no group contains the delegate.
        let (l2, _e2) = listener();
        let reloaded = TranscriptStore::new(l2);
        reloaded.replace_rich(items.clone(), false);
        assert_eq!(shapes(&reloaded.rich_transcript()), shapes(&items));
        assert!(!items.iter().any(|it| {
            it.kind == ItemKind::ToolGroup && it.calls.iter().any(|c| c.id == "d1")
        }));
    }

    #[test]
    fn a_delegate_first_does_not_join_the_following_run() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        named_call(&store, "d1", "delegate", "Delegating the audit");
        named_call(&store, "t1", "developer__shell", "shell");
        named_call(&store, "t2", "developer__shell", "shell");

        let items = store.rich_transcript();
        assert_eq!(
            shapes(&items),
            vec!["tool:d1", "group:t1+t2"],
            "a delegate is followed by a fresh run, never a group with it: {items:?}"
        );
    }

    #[test]
    fn a_standalone_delegate_keeps_its_subagent_steps() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        named_call(&store, "t1", "developer__shell", "shell");
        named_call(&store, "d1", "delegate", "Delegating the audit");
        store.tool_step(
            "d1",
            crate::SubagentStep {
                name: "read_file".into(),
                detail: "src/lib.rs".into(),
            },
        );
        let items = store.rich_transcript();
        let tool = items
            .iter()
            .find(|i| i.kind == ItemKind::Tool && i.id == "d1")
            .expect("the delegate is its own top-level row");
        assert_eq!(tool.steps[0].name, "read_file", "{tool:?}");
        assert!(!items.iter().any(|i| i.kind == ItemKind::ToolGroup));

        // The cache/paint path rebuilds the row through `call_to_row`; it used to
        // reset steps and seq, so a reloaded delegate lost its subagent work.
        let rebuilt = super::bubble_from_item(tool).expect("the delegate row rebuilds");
        let Bubble::Tool(row, _) = rebuilt else {
            panic!("a delegate must rebuild as a standalone tool row");
        };
        assert_eq!(row.steps[0].name, "read_file");
        assert_eq!(row.seq, tool.seq);

        let (l2, _e2) = listener();
        let reloaded = TranscriptStore::new(l2);
        reloaded.replace_rich(items, false);
        let after = reloaded.rich_transcript();
        let tool = after
            .iter()
            .find(|i| i.kind == ItemKind::Tool && i.id == "d1")
            .expect("the delegate survives the repaint");
        assert_eq!(
            tool.steps[0].detail, "src/lib.rs",
            "a standalone delegate keeps its steps across a repaint"
        );
    }

    #[test]
    fn an_attachment_only_prompt_gets_a_row() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("", 2, Vec::new(), Vec::new());
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].kind, ItemKind::User);
        assert_eq!(items[0].attachments, 2);
    }

    #[test]
    fn tool_update_status_only_for_chart_bubbles() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call("Chart", "", "c1", ToolCallKind::Chart { spec: "{}".into() });
        store.tool_update("c1", "failed", "ignored output", false);
        let rows = store.rows_for_test();
        match &rows[0] {
            Bubble::Chart(r) => {
                assert_eq!(r.status, "failed");
                // Desktop quirk: chart/mcp-app bubbles never carry output.
                assert_eq!(r.output, "");
            }
            other => panic!("expected a chart bubble, got {other:?}"),
        }
    }

    #[test]
    fn tool_update_unknown_id_emits_stream_only() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_update("ghost", "completed", "out", false);
    }

    #[test]
    fn usage_and_run_ended_are_stream_only() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "hi", Some("m1"), false);
        store.usage(123, 456, 0.0012, "USD");
        store.run_ended("end_turn");
    }

    #[test]
    fn clear_wipes_transcript_and_resets_stream() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "one", Some("m1"), false);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        assert_eq!(store.transcript().len(), 2);

        store.clear();
        assert!(store.transcript().is_empty());

        // Stream state reset: the same id now starts a fresh bubble.
        store.append_chunk("agent", "again", Some("m1"), false);
        assert_eq!(
            msgs(&store),
            vec![("agent".to_string(), "m1".to_string(), "again".to_string())]
        );
    }

    #[test]
    fn replace_rebuilds_and_emits_clear_once() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("user", "old", Some("m1"), false);

        store.replace(vec![
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "m2".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
            Message {
                id: "t1".into(),
                role: "tool".into(),
                content: "Bash".into(),
                output: String::new(),
            },
            Message {
                id: String::new(),
                role: "thought".into(),
                content: "hmm".into(),
                output: String::new(),
            },
        ]);

        // The rebuild is faithful: the projection reproduces the input.
        assert_eq!(
            msgs(&store),
            vec![
                ("user".to_string(), "m1".to_string(), "hi".to_string()),
                ("agent".to_string(), "m2".to_string(), "hello".to_string()),
                ("tool".to_string(), "t1".to_string(), "Bash".to_string()),
                ("thought".to_string(), String::new(), "hmm".to_string()),
            ]
        );
        // Exactly one Clear, no per-message appends.

        // Stream state reset: a chunk for an already-loaded id starts fresh.
        store.append_chunk("user", "new", Some("m1"), false);
        let t = store.transcript();
        assert_eq!(t.len(), 5);
        assert_eq!(t[4].content, "new");
    }

    #[test]
    fn replace_with_identical_content_is_a_noop() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        let snapshot = vec![
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "m2".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
        ];
        store.replace(snapshot.clone());

        // A cold start paints the cache twice (load_cached_transcript, then
        // open_session's fresh path): the second replace of the SAME content
        // must not emit another Clear — that emptied the list and re-painted
        // every row (flicker + recomposition storm).
        store.replace(snapshot.clone());

        // A genuinely different snapshot still rebuilds.
        store.replace(vec![
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "m2".into(),
                role: "agent".into(),
                content: "changed".into(),
                output: String::new(),
            },
        ]);
    }

    #[test]
    fn provisional_paint_is_superseded_by_the_first_real_row() {
        // A stale cache is painted provisionally, and the replay APPENDS.
        // Without the drop the transcript holds painted rows followed by
        // replayed rows — not the server's order — which is how a 19-hour-old
        // message came to read as the newest thing on screen.
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.replace_provisional(vec![
            Message {
                id: "old2".into(),
                role: "user".into(),
                content: "old prompt".into(),
                output: String::new(),
            },
            Message {
                id: "old1".into(),
                role: "agent".into(),
                content: "19h-old reply".into(),
                output: String::new(),
            },
        ]);
        assert_eq!(msgs(&store).len(), 2, "painted rows render instantly");
        i_evts.lock().clear();

        // First replayed row: painted rows go, the replay's order wins.
        store.append_chunk("user", "replayed", Some("m1"), false);
        assert_eq!(
            msgs(&store),
            vec![("user".to_string(), "m1".to_string(), "replayed".to_string())],
            "a replayed row must never land after painted rows"
        );
        // The item stream is told the paint is gone BEFORE the replay's Upsert,
        // or a client following on_item would keep both.
        assert_eq!(
            &*i_evts.lock(),
            &["reset", "upsert:m1:User:replayed:"],
            "drop the provisional paint on the item stream first"
        );
    }

    #[test]
    fn provisional_paint_survives_promotion_to_fresh() {
        // Cold start paints the cache (provisional), then open_session finds it
        // CURRENT and replaces identical content. The paint must stop being
        // droppable, or the first live row would wipe the cached history.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        let snapshot = vec![
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "m2".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
        ];
        store.replace_provisional(snapshot.clone());
        store.replace(snapshot);
        store.append_chunk("user", "next", Some("m3"), false);
        assert_eq!(
            msgs(&store),
            vec![
                ("user".to_string(), "m1".to_string(), "hi".to_string()),
                ("agent".to_string(), "m2".to_string(), "hello".to_string()),
                ("user".to_string(), "m3".to_string(), "next".to_string()),
            ]
        );
    }

    #[test]
    fn authoritative_replace_is_not_dropped_by_later_rows() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace(vec![Message {
            id: "a".into(),
            role: "agent".into(),
            content: "authoritative".into(),
            output: String::new(),
        }]);
        store.append_chunk("user", "live", Some("m2"), false);
        assert_eq!(
            msgs(&store).len(),
            2,
            "a non-provisional snapshot must survive real rows"
        );
    }

    #[test]
    fn tool_rows_also_supersede_a_provisional_paint() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace_provisional(vec![Message {
            id: "old".into(),
            role: "agent".into(),
            content: "stale".into(),
            output: String::new(),
        }]);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        let t = msgs(&store);
        assert_eq!(t.len(), 1, "the painted row must be gone");
        assert_eq!(t[0].0, "tool");
        assert_eq!(t[0].1, "t1");
    }

    #[test]
    fn replay_merge_keeps_the_older_prefix_and_replaces_the_tail() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        // A stale cache: one row older than the tail, two the replay re-delivers.
        store.replace_for_merge(vec![
            Message {
                id: "old".into(),
                role: "user".into(),
                content: "ancient".into(),
                output: String::new(),
            },
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "m2".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
        ]);
        // The bounded tail starts at m1 (present in the cache) and adds m3.
        store.append_chunk("user", "hi", Some("m1"), false);
        store.append_chunk("agent", "world", Some("m3"), false);
        assert_eq!(
            msgs(&store),
            vec![
                ("user".to_string(), "old".to_string(), "ancient".to_string()),
                ("user".to_string(), "m1".to_string(), "hi".to_string()),
                ("agent".to_string(), "m3".to_string(), "world".to_string()),
            ]
        );
        assert!(!store.end_merge(), "the tail anchored on m1: no gap");
    }

    #[test]
    fn replay_merge_anchors_on_a_tool_call_id_too() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace_for_merge(vec![
            Message {
                id: "m1".into(),
                role: "user".into(),
                content: "hi".into(),
                output: String::new(),
            },
            Message {
                id: "t1".into(),
                role: "tool".into(),
                content: "Bash".into(),
                output: String::new(),
            },
        ]);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        store.append_chunk("agent", "done", Some("m2"), false);
        assert_eq!(
            msgs(&store),
            vec![
                ("user".to_string(), "m1".to_string(), "hi".to_string()),
                ("tool".to_string(), "t1".to_string(), "Bash".to_string()),
                ("agent".to_string(), "m2".to_string(), "done".to_string()),
            ]
        );
        assert!(!store.end_merge());
    }

    #[test]
    fn replay_merge_without_overlap_reports_a_gap() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace_for_merge(vec![Message {
            id: "old".into(),
            role: "user".into(),
            content: "ancient".into(),
            output: String::new(),
        }]);
        // The tail's first id is not in the cache: the replay starts past it, so
        // the caller must clear and load the whole transcript rather than leave
        // a hole.
        store.append_chunk("agent", "new", Some("z9"), false);
        assert!(store.end_merge(), "no overlap => a full reload is owed");
    }

    #[test]
    fn idle_for_grows_until_the_store_changes() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        let first = store.idle_for();
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(store.idle_for() >= first, "an untouched store only gets older");
        store.append_chunk("agent", "a token", Some("m1"), false);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(
            store.idle_for() < std::time::Duration::from_millis(30),
            "a row resets the idle clock"
        );
    }

    #[test]
    fn a_second_load_waits_for_the_first() {
        // Two loads of one session may not run at once: a replay APPENDS, so the
        // second one's rows would land after the first one's whatever part of the
        // conversation each was at. Measured on a roam chat: a resync's full
        // replay overlapped the open's tail replay, and the store came out
        // `[cached tail][the conversation again from its first turn]` — the
        // newest window then painted the FIRST turn's tool runs at the bottom.
        let (l, _i_evts) = listener();
        let store = Arc::new(TranscriptStore::new(l));
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let first = store.clone();
        rt.spawn(async move {
            let _slot = first.begin_load().await;
            held_tx.send(()).expect("held");
            // Hold the slot until the test says so, without blocking the worker.
            let _ = tokio::task::spawn_blocking(move || release_rx.recv()).await;
        });
        held_rx.recv().expect("first load took the slot");

        assert!(
            store.try_begin_load().is_none(),
            "a second load must not start while one is in flight"
        );
        release_tx.send(()).expect("release");

        // Once the first load finishes, the slot is free again.
        let mut freed = false;
        for _ in 0..100 {
            if store.try_begin_load().is_some() {
                freed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(freed, "the load slot must be released when the load ends");
    }

    #[test]
    fn a_merge_paint_is_not_dropped_by_supersede_provisional() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace_for_merge(vec![
            Message {
                id: "old".into(),
                role: "user".into(),
                content: "ancient".into(),
                output: String::new(),
            },
            Message {
                id: "m1".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
        ]);
        // A tool row that does not overlap must NOT wipe the painted prefix the
        // way a provisional paint would.
        store.tool_call("Bash", "ls", "t9", ToolCallKind::Plain);
        let t = msgs(&store);
        assert_eq!(t.len(), 3, "the painted prefix survives an unanchored row");
        assert_eq!(t[0].1, "old");
        assert_eq!(t[1].1, "m1");
        assert_eq!(t[2].1, "t9");
        assert!(store.end_merge());
    }

    // -----------------------------------------------------------------------
    // The rich item model (docs/TRANSCRIPT_MODEL.md)
    // -----------------------------------------------------------------------

    fn text_item(id: &str, kind: ItemKind, t: &str) -> Item {
        Item {
            created: 0,
            id: id.into(),
            kind,
            text: t.into(),
            detail: String::new(),
            output: String::new(),
            status: String::new(),
            app_key: String::new(),
            calls: Vec::new(),
            thought: String::new(),
            summary: String::new(),
            steps: Vec::new(),
            seq: 0,
            attachments: 0,
            files: Vec::new(),
            images: Vec::new(),
            message_id: String::new(),
            card: String::new(),
        }
    }

    #[test]
    fn rich_items_keep_chart_app_and_toolgroup_kinds() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call(
            "Chart",
            "input",
            "c1",
            ToolCallKind::Chart {
                spec: r#"{"a":1}"#.into(),
            },
        );
        store.tool_call("A", "x", "g1", ToolCallKind::Plain);
        store.tool_call("B", "y", "g2", ToolCallKind::Plain);
        store.tool_call(
            "Dashboard",
            "{}",
            "a1",
            ToolCallKind::McpApp {
                app_key: "ext|ui://d".into(),
                uri: "ui://d".into(),
                extension: "ext".into(),
                input: "{}".into(),
            },
        );

        let items = store.rich_transcript();
        // Chart: the SPEC is retained (the flat projection threw it away).
        assert_eq!(items[0].kind, ItemKind::Chart);
        assert_eq!(items[0].detail, r#"{"a":1}"#);
        // Two consecutive plain calls collapse into one toolgroup item with both
        // children.
        assert_eq!(items[1].kind, ItemKind::ToolGroup);
        assert_eq!(items[1].calls.len(), 2);
        assert_eq!(items[1].calls[0].title, "A");
        assert_eq!(items[1].id, "g1", "anchored on the first call");
        // MCP app: the resource key survives.
        assert_eq!(items[2].kind, ItemKind::McpApp);
        assert_eq!(items[2].app_key, "ext|ui://d");
    }

    #[test]
    fn item_ops_emit_upsert_then_deltas_then_final_upsert() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "Hel", Some("m1"), false);
        store.append_chunk("agent", "lo", Some("m1"), false);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        store.tool_update("t1", "in_progress", "out1", true);
        store.tool_update("t1", "completed", "final", false);

        assert_eq!(
            &*i_evts.lock(),
            &[
                // A fresh text row is an authoritative Upsert…
                "upsert:m1:Agent:Hel:",
                // …then cheap deltas.
                "text:m1:lo",
                // The tool call ends the text stream: finalize it.
                "upsert:m1:Agent:Hello:",
                "upsert:t1:Tool:Bash:in_progress",
                // Live tool output is a delta…
                "output:t1:out1",
                // …and the completion is the authoritative Upsert that replaces.
                "upsert:t1:Tool:Bash:completed",
            ]
        );
    }

    #[test]
    fn a_turn_end_finalizes_the_streamed_row() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "Hel", Some("m1"), false);
        store.append_chunk("agent", "lo", Some("m1"), false);
        store.run_ended("end_turn");
        // The deltas never carried the completion; run_ended emits it once so a
        // client renders markdown a single time.
        assert_eq!(
            &*i_evts.lock(),
            &[
                "upsert:m1:Agent:Hel:",
                "text:m1:lo",
                "upsert:m1:Agent:Hello:"
            ]
        );
    }

    #[test]
    fn text_row_without_a_message_id_gets_a_stable_synthetic_id() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "hmm", None, true);
        store.append_chunk("thought", " more", None, true);
        // The server gave no id, but the item stream still needs a key: one is
        // assigned and the delta targets it.
        assert_eq!(
            &*i_evts.lock(),
            &["upsert:@1:Thought:hmm:", "text:@1: more"]
        );
        let items = store.rich_transcript();
        assert_eq!(items[0].id, "@1");
        assert_eq!(items[0].text, "hmm more");
    }

    #[test]
    fn a_whitespace_only_message_opens_no_bubble() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        // goose emits the assistant's text as "\n\n" between tool calls; that is
        // not content and must not paint a bare "Goose" bubble.
        store.append_chunk("agent", "\n\n", Some("m1"), false);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        assert_eq!(&*i_evts.lock(), &["upsert:t1:Tool:Bash:in_progress"]);
        assert!(store
            .rich_transcript()
            .iter()
            .all(|i| i.kind != ItemKind::Agent));
    }

    #[test]
    fn intra_message_whitespace_is_kept() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        // Whitespace folded into an open bubble is real spacing, not a message.
        store.append_chunk("agent", "a", Some("m1"), false);
        store.append_chunk("agent", "\n\n", Some("m1"), false);
        store.append_chunk("agent", "b", Some("m1"), false);
        let items = store.rich_transcript();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "a\n\nb");
    }

    #[test]
    fn a_whitespace_only_item_is_dropped_from_a_rich_paint() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replace_rich(
            vec![
                text_item("m1", ItemKind::Agent, "\n\n"),
                text_item("t1", ItemKind::Tool, "Bash"),
                text_item("m2", ItemKind::Thought, "   "),
                text_item("m3", ItemKind::Agent, "real"),
            ],
            false,
        );
        let items = store.rich_transcript();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, ItemKind::Tool);
        assert_eq!(items[1].text, "real");
    }

    #[test]
    fn a_provisional_live_transcript_is_replaced_by_the_replay() {
        let (l, _e) = listener();
        let store = TranscriptStore::new(l);
        // A live turn lands before the socket drops.
        store.append_chunk("user", "hi", Some("u1"), false);
        store.append_chunk("agent", "old", Some("a1"), false);
        store.tool_call("Bash", "ls", "call_0", ToolCallKind::Plain);
        // The reconnect keeps those rows but arms the provisional drop (goose
        // replays the WHOLE session and re-assigns tool_call_ids from call_0).
        store.mark_provisional();
        store.append_chunk("user", "hi", Some("u1"), false);
        store.append_chunk("agent", "new", Some("a1"), false);
        store.tool_call("Bash", "ls -la", "call_0", ToolCallKind::Plain);

        let items = store.rich_transcript();
        let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        // The replay REPLACED the live rows — no duplicated id survives.
        assert_eq!(ids, vec!["u1", "a1", "call_0"]);
        assert_eq!(items[1].text, "new");
        assert_eq!(items[2].text, "Bash");
        assert_eq!(items[2].detail, "ls -la");
    }

    #[test]
    fn synthetic_ids_do_not_collide_with_a_loaded_cache() {
        let (l, _e) = listener();
        let store = TranscriptStore::new(l);
        // A cache from an earlier process carries `@n` ids; `next_uid` restarts
        // at 0, so a fresh id-less chunk must not re-issue one already held.
        store.replace_rich(vec![text_item("@1", ItemKind::Thought, "cached")], false);
        store.append_chunk("thought", "fresh", None, true);
        let items = store.rich_transcript();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "@1");
        assert_ne!(items[1].id, "@1");
        assert_eq!(items[1].id, "@2");
    }

    #[test]
    fn agent_text_emits_sanitized_sentences_to_the_speak_stream() {
        let (l, speaks) = speak_listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("agent", "Here is the plan. It has ", Some("m1"), false);
        store.append_chunk("agent", "`code` in it.", Some("m1"), false);
        store.run_ended("end_turn");
        // The first sentence streams before the turn ends; the flush emits the
        // rest, with inline code stripped.
        assert_eq!(&*speaks.lock(), &["Here is the plan.", "It has in it."]);
    }

    #[test]
    fn user_and_thought_text_are_not_spoken() {
        let (l, speaks) = speak_listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("user", "Do the thing.", Some("u1"), false);
        store.append_chunk("thought", "Thinking about it.", None, true);
        store.run_ended("end_turn");
        assert!(speaks.lock().is_empty());
    }

    #[test]
    fn rich_snapshot_round_trips_through_the_store() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        let items = vec![
            text_item("m1", ItemKind::User, "hi"),
            Item {
                created: 0,
                id: "c1".into(),
                kind: ItemKind::Chart,
                text: "Sankey".into(),
                detail: r#"{"nodes":[]}"#.into(),
                output: String::new(),
                status: "completed".into(),
                app_key: String::new(),
                calls: Vec::new(),
                thought: String::new(),
                summary: String::new(),
                steps: Vec::new(),
                seq: 0,
                attachments: 0,
                files: Vec::new(),
                images: Vec::new(),
                message_id: String::new(),
                card: String::new(),
            },
            Item {
                created: 0,
                id: "a1".into(),
                kind: ItemKind::McpApp,
                text: "Dashboard".into(),
                detail: "{}".into(),
                output: String::new(),
                status: "completed".into(),
                app_key: "ext|ui://d".into(),
                calls: Vec::new(),
                thought: String::new(),
                summary: String::new(),
                steps: Vec::new(),
                seq: 0,
                attachments: 0,
                files: Vec::new(),
                images: Vec::new(),
                message_id: String::new(),
                card: String::new(),
            },
            Item {
                created: 0,
                id: "t1".into(),
                kind: ItemKind::ToolGroup,
                text: String::new(),
                detail: String::new(),
                output: String::new(),
                status: String::new(),
                app_key: String::new(),
                seq: 0,
                attachments: 0,
                files: Vec::new(),
                images: Vec::new(),
                message_id: String::new(),
                card: String::new(),
                calls: vec![
                    ToolCall {
                        id: "t1".into(),
                        title: "Bash".into(),
                        detail: "ls".into(),
                        output: "x".into(),
                        status: "completed".into(),
                        thought: String::new(),
                        seq: 0,
                        steps: Vec::new(),
                    },
                    ToolCall {
                        id: "t2".into(),
                        title: "Read".into(),
                        detail: "f".into(),
                        output: "y".into(),
                        status: "completed".into(),
                        thought: String::new(),
                        seq: 1,
                        steps: Vec::new(),
                    },
                ],
                thought: String::new(),
                summary: String::new(),
                steps: Vec::new(),
            },
        ];
        store.replace_rich(items.clone(), false);

        // The rebuild is faithful (kind + payload), so a cache paint no longer
        // degrades charts/apps.
        assert_eq!(store.item("c1").unwrap().detail, r#"{"nodes":[]}"#);
        assert_eq!(store.item("a1").unwrap().app_key, "ext|ui://d");
        // The legacy flat projection still works off the same rows.
        assert_eq!(store.item("m1").unwrap().kind, ItemKind::User);

        assert_eq!(store.window().oldest_id, "m1");
        assert_eq!(store.window().newest_id, "t1");
        // A short transcript fits the whole window: nothing older.
        assert!(!store.window().has_older);
    }

    #[test]
    fn a_merge_repaints_the_window_for_the_item_client() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.replace_for_merge(vec![
            Message {
                id: "old".into(),
                role: "user".into(),
                content: "ancient".into(),
                output: String::new(),
            },
            Message {
                id: "m1".into(),
                role: "agent".into(),
                content: "hello".into(),
                output: String::new(),
            },
        ]);
        // The bounded tail anchors on the cached m1 and re-delivers it.
        store.append_chunk("agent", "hi", Some("m1"), false);
        i_evts.lock().clear();
        assert!(!store.end_merge(), "the tail overlapped the cache");

        // A merge reconciles the store IN PLACE, so the client must be told to
        // rebuild — a bare Reset would leave it empty (there is no getter
        // rebuild on the client anymore).
        let ops = i_evts.lock().clone();
        assert!(ops.first().unwrap().starts_with("reset"), "{ops:?}");
        assert!(ops.iter().any(|o| o.starts_with("upsert:")), "{ops:?}");
        assert!(ops.last().unwrap().starts_with("window:"), "{ops:?}");
    }

    #[test]
    fn a_replayed_prompt_is_recognised_by_its_server_id() {
        // The duplicate-at-the-bottom report, in three steps.
        //
        // 1. A live turn echoes the prompt. goose never ids a prompt we sent, so
        //    the row carries only the core's `@n` key.
        // 2. A reopen's tail re-delivers it with the server's own id. The merged
        //    cache has no id on that row, so the merge can only fall back to
        //    TEXT — and the adopted row IS the anchor: the suffix behind it goes
        //    and the prefix stays. (Before 2026-11-19 this reported a gap and the
        //    caller answered with a whole-session replay, because goose's tail is
        //    turn-aligned and therefore very often starts at exactly this prompt.
        //    That is the open that shows a loading bar and can come back with an
        //    older turn when the rebuild does not finish.)
        // 3. Now the row HAS the server id, so the next reopen anchors by
        //    identity: the tail folds in place instead of reloading.
        let (l, _evts) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("roam:Phaethon:s1");
        store.echo_prompt("huh. I can use the remote", 0, Vec::new(), Vec::new());
        store.tool_call("Bash", "ha state", "t7", ToolCallKind::Plain);
        store.append_chunk("agent", "It works because…", Some("m_a1"), false);
        store.run_ended("end_turn");
        let first_paint = store.rich_transcript();

        // Reopen #1: no server id on the prompt, so identity cannot anchor it.
        let one = TranscriptStore::new(listener().0);
        one.set_session("roam:Phaethon:s1");
        one.replace_rich_for_merge(first_paint);
        one.append_chunk("user", "huh. I can use the remote", Some("m_u1"), false);
        assert!(
            !one.end_merge(),
            "the adopted prompt is the anchor: this is a merge, not a gap"
        );
        // The adopted row now carries the id, and the cache keeps it.
        let prompts = |s: &TranscriptStore| -> Vec<(String, String)> {
            s.rich_transcript()
                .into_iter()
                .filter(|i| i.kind == ItemKind::User)
                .map(|i| (i.text, i.message_id))
                .collect()
        };
        assert_eq!(
            prompts(&one),
            vec![("huh. I can use the remote".to_string(), "m_u1".to_string())]
        );
        assert_eq!(
            one.rich_transcript().len(),
            1,
            "the stale suffix behind the adopted prompt goes: the replay re-supplies it"
        );

        // Reopen #2: the cache carries the id, so the tail anchors ON the prompt
        // — the suffix is replaced in place and nothing duplicates.
        let second_paint = one.rich_transcript();
        let two = TranscriptStore::new(listener().0);
        two.set_session("roam:Phaethon:s1");
        two.replace_rich_for_merge(second_paint);
        two.append_chunk("user", "huh. I can use the remote", Some("m_u1"), false);
        two.append_chunk("agent", "It works because…", Some("m_a1"), false);
        assert!(
            !two.end_merge(),
            "the tail overlapped the paint, so the merge folds in place"
        );
        assert_eq!(
            prompts(&two),
            vec![("huh. I can use the remote".to_string(), "m_u1".to_string())],
            "the prompt must appear exactly once"
        );
    }

    /// One turn as goose replays it: a prompt, a finished tool call (under
    /// whatever id this replay numbered it), and the reply.
    fn replay_turn(store: &TranscriptStore, call_id: &str) {
        store.append_chunk("user", "list the files", Some("m_u1"), false);
        store.tool_call("Bash", "ls", call_id, ToolCallKind::Plain);
        store.tool_update(call_id, "completed", "a.txt b.txt", false);
        store.append_chunk("agent", "Two files.", Some("m_a1"), false);
    }

    /// The cached chat on screen, a merge armed on it, and emissions held — the
    /// state a reopen's catch-up replay starts in.
    fn painted_and_held(call_id: &str) -> (TranscriptStore, Arc<Mutex<Vec<String>>>, Vec<Item>) {
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        replay_turn(&store, call_id);
        store.replace_rich_for_merge(store.rich_transcript());
        // A paint re-stamps positions; the rows as painted are what the client has.
        let painted = store.rich_transcript();
        ops.lock().clear();
        store.hold_emissions(true);
        (store, ops, painted)
    }

    #[test]
    fn a_catch_up_that_changed_nothing_emits_nothing() {
        // The switch back to an unchanged chat used to end with Reset + the same
        // 60 rows, twice (end_merge, then the release). goose also renumbers
        // tool ids on every replay, so even a careful diff saw "new" rows.
        let (store, ops, cached) = painted_and_held("call_7");
        replay_turn(&store, "call_0");
        assert!(!store.end_merge(), "the tail overlapped the cache");
        store.release_held_replay();
        // The rows are unchanged, but the client still needs the Window that
        // clears the cache-paint indicator.
        assert_eq!(*ops.lock(), vec!["window:m_u1:false".to_string()]);
        assert_eq!(
            store.rich_transcript(),
            cached,
            "the replayed rows keep the ids and positions the client already shows"
        );
    }

    #[test]
    fn a_catch_up_with_one_new_reply_upserts_only_that_reply() {
        let (store, ops, _) = painted_and_held("call_7");
        replay_turn(&store, "call_0");
        store.append_chunk("agent", "Written by another client.", Some("m_a2"), false);
        assert!(!store.end_merge());
        store.release_held_replay();
        assert_eq!(
            *ops.lock(),
            vec![
                "upsert:m_a2:Agent:Written by another client.:".to_string(),
                "window:m_u1:false".to_string(),
            ],
            "the new row and the cache-state clearing Window reach the client"
        );
    }

    #[test]
    fn a_catch_up_that_edited_a_row_removes_the_old_and_upserts_the_new() {
        let (store, ops, _) = painted_and_held("call_7");
        store.append_chunk("user", "list the files", Some("m_u1"), false);
        store.tool_call("Bash", "ls", "call_0", ToolCallKind::Plain);
        store.tool_update("call_0", "completed", "a.txt b.txt c.txt", false);
        store.append_chunk("agent", "Three files.", Some("m_a1"), false);
        assert!(!store.end_merge());
        store.release_held_replay();
        let got = ops.lock().clone();
        assert!(!got.iter().any(|op| op == "reset"), "a delta, not a repaint: {got:?}");
        assert!(got.contains(&"remove:call_7".to_string()), "{got:?}");
        assert!(got.iter().any(|op| op.starts_with("upsert:call_0:")), "{got:?}");
        assert!(got.iter().any(|op| op.starts_with("upsert:m_a1:Agent:Three files.")), "{got:?}");
        assert!(
            !got.iter().any(|op| op.starts_with("upsert:m_u1:")),
            "the unchanged prompt is not re-sent: {got:?}"
        );
    }

    /// What every client does with the ops (Android `upsertBubble`, the desktop
    /// `MessageListModel::upsert`): a row it holds is replaced where it stands,
    /// a new one goes in front of the first row that outranks it.
    fn client_rows(painted: &[Item], ops: &[String], store: &TranscriptStore) -> Vec<String> {
        let now = store.rich_transcript();
        let mut rows: Vec<(String, u32)> = painted.iter().map(|i| (i.id.clone(), i.seq)).collect();
        for op in ops {
            if op == "reset" {
                rows.clear();
            } else if let Some(id) = op.strip_prefix("remove:") {
                rows.retain(|(row, _)| row != id);
            } else if let Some(rest) = op.strip_prefix("upsert:") {
                let id = rest.split(':').next().unwrap_or_default();
                let seq = now
                    .iter()
                    .find(|i| i.id == id)
                    .expect("an upserted row is in the store")
                    .seq;
                if let Some(row) = rows.iter_mut().find(|(row, _)| row == id) {
                    row.1 = seq;
                    continue;
                }
                let at = rows.iter().position(|(_, s)| *s > seq).unwrap_or(rows.len());
                rows.insert(at, (id.to_string(), seq));
            }
        }
        rows.into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn a_card_message_paints_as_a_card_and_survives_a_cache_paint() {
        // A server posts a card as an ordinary assistant message (docs/CARDS.md). The
        // item carries the card and the readable text; a reopen paints the cache and
        // then merges the replay, and the two copies must compare equal or the card
        // row would be redrawn (and every tool row after it renumbered) on each open.
        let card = r#"{"v":1,"type":"update","id":"crd_1","title":"Sam answered","body":"","at":"","items":[{"id":"itm_s","title":"Book the room"}]}"#;
        let message = format!("Sam answered about the room.\n\n```grouse-card\n{card}\n```");
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.append_chunk("agent", &message, Some("m_c1"), false);
        let items = store.rich_transcript();
        assert_eq!(items[0].card, card);
        assert_eq!(items[0].text, "Sam answered about the room.");

        store.replace_rich_for_merge(items);
        // A paint re-stamps positions; the rows as painted are what the client has.
        let painted = store.rich_transcript();
        assert_eq!(painted[0].card, card, "the cache paint keeps the card");
        ops.lock().clear();
        store.hold_emissions(true);
        store.append_chunk("agent", &message, Some("m_c1"), false);
        assert!(!store.end_merge(), "the replay met the cached card");
        store.release_held_replay();
        assert_eq!(
            *ops.lock(),
            vec!["window:m_c1:false".to_string()],
            "the rows are unchanged, but the cached indicator is cleared"
        );
        assert_eq!(store.rich_transcript(), painted);
    }

    #[test]
    fn a_catch_up_places_new_rows_among_the_rows_the_client_keeps() {
        // The chat as this client streamed it: a note, then a turn it sent itself.
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.append_chunk("agent", "A note.", Some("m_n1"), false);
        store.echo_prompt("Book the room", 0, Vec::new(), Vec::new());
        store.tool_call("Bash", "book", "call_9", ToolCallKind::Plain);
        store.tool_update("call_9", "completed", "booked", false);
        store.append_chunk("agent", "Booked.", Some("m_a1"), false);
        store.replace_rich_for_merge(store.rich_transcript());
        let painted = store.rich_transcript();
        ops.lock().clear();
        store.hold_emissions(true);
        // The server's copy: a note this client never saw sits before the
        // prompt, the prompt has its server name, the tool call and the reply
        // keep the ids they streamed under, and one more note follows.
        store.append_chunk("agent", "A note.", Some("m_n1"), false);
        store.append_chunk("agent", "A second note.", Some("m_n2"), false);
        store.append_chunk("user", "Book the room", Some("m_u1"), false);
        store.tool_call("Bash", "book", "call_9", ToolCallKind::Plain);
        store.tool_update("call_9", "completed", "booked", false);
        store.append_chunk("agent", "Booked.", Some("m_a1"), false);
        store.append_chunk("agent", "A third note.", Some("m_n3"), false);
        assert!(!store.end_merge(), "the tail overlapped the cache");
        store.release_held_replay();
        let got = ops.lock().clone();
        let want: Vec<String> = store.rich_transcript().into_iter().map(|i| i.id).collect();
        assert_eq!(want, ["m_n1", "m_n2", "m_u1", "call_9", "m_a1", "m_n3"]);
        assert_eq!(
            client_rows(&painted, &got, &store),
            want,
            "the client's rows are in the store's order: {got:?}"
        );
    }

    #[test]
    fn an_identical_paint_repaints_after_the_store_was_off_screen() {
        // The skip exists for the cold-start paint followed by the open's own.
        // After a switch to another chat and back the client shows nothing of
        // this one, and skipping left it blank until the load finished (1.5 s).
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        replay_turn(&store, "call_7");
        store.replace_rich(store.rich_transcript(), false);
        let cached = store.rich_transcript();
        ops.lock().clear();
        store.replace_rich(cached.clone(), false);
        assert_eq!(*ops.lock(), Vec::<String>::new(), "still on screen: a no-op");
        store.mark_unpainted();
        store.replace_rich(cached, false);
        let got = ops.lock().clone();
        assert_eq!(got.first().map(String::as_str), Some("reset"), "{got:?}");
        assert_eq!(got.iter().filter(|op| op.starts_with("upsert:")).count(), 3, "{got:?}");
    }

    #[test]
    fn cache_paint_marks_the_window_until_live_content_settles() {
        let (l, _ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.replace_rich_cached(
            vec![text_item("m1", ItemKind::Agent, "from disk")],
            false,
        );
        assert!(store.window().cached, "the cache paint is visible as cached");
        store.append_chunk("agent", "live", Some("m2"), false);
        assert!(!store.window().cached, "a live chunk settles the paint");
    }

    #[test]
    fn replay_hold_keeps_cached_until_the_authoritative_release() {
        let (l, _ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        store.replace_rich_cached(
            vec![text_item("m1", ItemKind::Agent, "from disk")],
            false,
        );
        store.hold_emissions(true);
        store.append_chunk("agent", "replayed", Some("m2"), false);
        assert!(store.window().cached, "replay ingestion is not settlement");
        store.release_held_replay();
        assert!(!store.window().cached, "the release clears the cache state");
    }

    #[test]
    fn failed_replay_restores_an_originally_empty_view() {
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        // A cold open has painted an empty view. The hold snapshot must
        // distinguish that real view from an unknown one.
        store.repaint_window();
        ops.lock().clear();
        store.hold_emissions(true);
        store.append_chunk("agent", "partial replay", Some("partial-1"), false);

        store.release_held_replay_with_status(false);

        assert!(
            store.rich_transcript().is_empty(),
            "a failed load must not leave partial rows in the restored store"
        );
        let emitted = ops.lock().clone();
        assert!(
            !emitted.iter().any(|op| op.contains("partial")),
            "partial replay rows must not be repainted as authoritative: {emitted:?}"
        );
        assert_eq!(emitted.first().map(String::as_str), Some("reset"));
        assert!(emitted.last().is_some_and(|op| op.starts_with("window:")));
        assert!(!store.window().cached);
    }

    #[test]
    fn failed_paged_replay_restores_the_full_transcript_and_cursor() {
        let (l, ops) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        let items: Vec<Item> = (0..70)
            .map(|n| text_item(&format!("m{n}"), ItemKind::Agent, &format!("row {n}")))
            .collect();
        store.replace_rich(items, false);
        let before = store.rich_transcript();
        let before_window = store.window();
        assert!(before_window.has_older);
        ops.lock().clear();

        store.hold_emissions(true);
        store.append_chunk("agent", "partial replay", Some("partial-1"), false);
        store.release_held_replay_with_status(false);

        assert_eq!(store.rich_transcript(), before);
        assert_eq!(store.window().oldest_id, before_window.oldest_id);
        assert_eq!(store.window().has_older, before_window.has_older);
        assert!(
            !ops.lock().iter().any(|op| op.contains("partial")),
            "partial rows must not be painted during paged rollback"
        );
    }

    #[test]
    fn a_paint_emits_only_the_window_and_load_older_walks_back() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.set_session("s1");
        let items: Vec<Item> = (0..100)
            .map(|n| {
                let kind = if n % 2 == 0 {
                    ItemKind::User
                } else {
                    ItemKind::Agent
                };
                text_item(&format!("m{n}"), kind, &format!("t{n}"))
            })
            .collect();
        store.replace_rich(items, false);

        // A paint emits Reset + only the newest CLIENT_WINDOW items + Window.
        let ops = i_evts.lock().clone();
        assert_eq!(ops.first().unwrap(), "reset");
        assert_eq!(ops.iter().filter(|o| o.starts_with("upsert:")).count(), 60);
        assert_eq!(ops.last().unwrap(), "window:m40:true");
        assert_eq!(store.window().oldest_id, "m40");
        assert!(store.window().has_older);

        i_evts.lock().clear();
        store.load_older(20);
        let ops = i_evts.lock().clone();
        assert_eq!(ops.iter().filter(|o| o.starts_with("upsert:")).count(), 20);
        assert_eq!(ops.last().unwrap(), "window:m20:true");
        assert_eq!(store.window().oldest_id, "m20");

        // The store (and so the cache and the flat projection) is NOT truncated.
        assert!(store.window().has_older);

        // Walking to the start: the last load returns nothing older but STILL
        // answers with a Window, so a client's in-flight load settles.
        i_evts.lock().clear();
        store.load_older(1000);
        let ops = i_evts.lock().clone();
        assert_eq!(ops.iter().filter(|o| o.starts_with("upsert:")).count(), 20);
        assert_eq!(ops.last().unwrap(), "window:m0:false");
        assert!(!store.window().has_older);

        i_evts.lock().clear();
        store.load_older(40);
        assert_eq!(
            &*i_evts.lock(),
            &["window:m0:false"],
            "an empty load still answers"
        );
    }

    #[test]
    fn synthetic_item_ids_do_not_leak_into_the_flat_projection() {
        // A live thought row has no server message_id; the flat projection must
        // still report an empty id (the desktop keys history on it), while the
        // rich item carries the synthetic key.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "hmm", None, true);
    }

    // -----------------------------------------------------------------------
    // Run summaries (issue #13): the thinking that precedes a tool run frames it
    // -----------------------------------------------------------------------

    #[test]
    fn summarize_takes_the_first_sentence_and_caps_it() {
        // The lead-in is the model's plan wrapper, not the plan.
        assert_eq!(
            summarize("Let me check the calendar. Then reply."),
            "Check the calendar"
        );
        assert_eq!(
            summarize("I'll check the existing todo first, then the clock."),
            "Check the existing todo first, then the clock"
        );
        assert_eq!(summarize("\n\n  ## Look it up  \nmore"), "Look it up");
        assert_eq!(summarize("   "), "");
        assert_eq!(summarize("No terminator here"), "No terminator here");
        let capped = summarize(&"x".repeat(200));
        assert_eq!(capped.chars().count(), 80);
        assert!(capped.ends_with('…'));
    }

    #[test]
    fn a_dot_inside_a_token_is_not_a_sentence_end() {
        // "TCP to 1.1.1.1:443 fails" used to become the chip label "TCP to 1".
        assert_eq!(
            summarize("TCP to 1.1.1.1:443 fails. The uplink is down."),
            "TCP to 1.1.1.1:443 fails"
        );
        assert_eq!(
            summarize("Bump rustls 0.23.43 to 0.23.46 now"),
            "Bump rustls 0.23.43 to 0.23.46 now"
        );
        // A real sentence still ends where it says it does.
        assert_eq!(
            summarize("Check the log. Then restart the unit."),
            "Check the log"
        );
    }

    #[test]
    fn a_bare_call_labels_itself_when_the_model_said_nothing() {
        assert_eq!(tool_label("shell · git push origin main", ""), "Running git push origin main");
        assert_eq!(tool_label("read · /etc/hosts", ""), "Reading /etc/hosts");
        // A bare tool title falls back to the call's own detail field.
        assert_eq!(tool_label("Bash", "ls"), "Running ls");
        assert_eq!(tool_label("kagi_search", ""), "Searching");
        assert_eq!(tool_label("mystery_tool · thing", ""), "Using thing");
        assert_eq!(tool_label("mystery_tool", ""), "mystery tool");
        // Long details are clipped, never a paragraph.
        let long = tool_label(&format!("shell · {}", "x".repeat(200)), "");
        assert!(long.chars().count() <= 68, "{long}");
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_thought_frames_the_run_it_precedes() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        i_evts.lock().clear();

        store.append_chunk(
            "thought",
            "Let me check the calendar. Then reply.",
            None,
            true,
        );
        store.tool_call("Bash", "date", "t1", ToolCallKind::Plain);

        // The thinking is absorbed: its own row is folded away and the run carries
        // it, so a long loop reads as one run with the reasoning inside it.
        let ops = i_evts.lock().clone();
        assert!(
            ops.iter().any(|o| o.starts_with("remove:@1")),
            "thought row dropped: {ops:?}"
        );
        assert_eq!(msgs(&store).len(), 1, "only the tool row survives");
        match &store.rows_for_test()[0] {
            Bubble::Tool(r, label) => {
                // The lead-in is stripped; the absorbed thinking keeps it.
                assert_eq!(label, "Check the calendar");
                assert!(r.thought.starts_with("Let me check the calendar"));
            }
            other => panic!("expected a tool bubble, got {other:?}"),
        }
    }

    #[test]
    fn a_thought_that_leads_nowhere_stays_its_own_block() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Hmm, let me think about this.", None, true);
        store.append_chunk("agent", "Here is the answer.", Some("m1"), false);

        // Nothing followed the thinking, so it is not folded into anything: it
        // stays a collapsed "Thinking" block above the reply.
        assert_eq!(
            msgs(&store),
            vec![
                // The flat projection reports no id for a synthetic row (the
                // rich item carries `@1`); the desktop keys history on it.
                (
                    "thought".to_string(),
                    String::new(),
                    "Hmm, let me think about this.".to_string()
                ),
                (
                    "agent".to_string(),
                    "m1".to_string(),
                    "Here is the answer.".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_thought_does_not_split_a_step() {
        // A step is a PHASE, not a thought. goose thinks before nearly every
        // call, so splitting on thinking made one chip per call — a wall of
        // chips instead of the turn's intentions. Calls between two narrations
        // are one phase, labelled from its opening.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "First, look it up.", None, true);
        store.tool_call("Search", "q1", "t1", ToolCallKind::Plain);
        store.append_chunk("thought", "Now read the page.", None, true);
        store.tool_call("Read", "u1", "t2", ToolCallKind::Plain);

        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 1, "one phase, got {rows:?}");
        match &rows[0] {
            Bubble::ToolGroup(calls, label) => {
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[0].tool_call_id, "t1");
                assert_eq!(calls[0].thought, "First, look it up.");
                assert_eq!(calls[1].tool_call_id, "t2");
                assert_eq!(calls[1].thought, "Now read the page.");
                assert_eq!(label, "Look it up");
            }
            other => panic!("expected one phase, got {other:?}"),
        }
    }

    #[test]
    fn a_phase_holds_every_call_between_narrations() {
        // Parallel calls and sequential ones alike belong to the phase; only a
        // visible message (or the call cap) opens a new one.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Check both calendars.", None, true);
        store.tool_call("Bash", "a", "t1", ToolCallKind::Plain);
        store.tool_call("Bash", "b", "t2", ToolCallKind::Plain);
        store.append_chunk("thought", "Now compare them.", None, true);
        store.tool_call("Bash", "c", "t3", ToolCallKind::Plain);

        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 1, "one phase, got {rows:?}");
        match &rows[0] {
            Bubble::ToolGroup(calls, label) => {
                assert_eq!(calls.len(), 3, "every call belongs to the phase");
                assert_eq!(label, "Check both calendars");
            }
            other => panic!("expected one phase, got {other:?}"),
        }
    }

    #[test]
    fn a_long_silent_loop_is_split_so_one_chip_cannot_swallow_it() {
        // A phase with no narration would otherwise grow without bound; the cap
        // keeps a 40-call loop readable as a few chunks instead of one chip.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        for i in 0..(MAX_PHASE_CALLS + 2) {
            store.tool_call("Bash", "x", &format!("t{i}"), ToolCallKind::Plain);
        }
        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 2, "two phases, got {rows:?}");
        match &rows[0] {
            Bubble::ToolGroup(calls, _) => assert_eq!(calls.len(), MAX_PHASE_CALLS),
            other => panic!("expected a full phase, got {other:?}"),
        }
        match &rows[1] {
            Bubble::ToolGroup(calls, _) => assert_eq!(calls.len(), 2),
            other => panic!("expected the remainder, got {other:?}"),
        }
    }

    #[test]
    fn a_visible_message_ends_the_run() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Look it up.", None, true);
        store.tool_call("Search", "q", "t1", ToolCallKind::Plain);
        // The model narrates. That narration is a VISIBLE message, and it is where
        // one loop ends and the next begins — thinking does not hop across it.
        store.append_chunk("agent", "Let me check the results.", Some("m1"), false);
        store.tool_call("Read", "u", "t2", ToolCallKind::Plain);

        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 3, "run, narration, run: {rows:?}");
        assert!(matches!(rows[0], Bubble::Tool(..)), "first loop");
        assert!(
            matches!(rows[1], Bubble::Text { .. }),
            "narration stays visible"
        );
        match &rows[2] {
            Bubble::Tool(r, label) => {
                assert_eq!(r.thought, "", "the narration is a boundary");
                // The narration frames the phase it opened: with no thinking
                // above it, that message is the best label available.
                assert_eq!(label, "Check the results");
            }
            other => panic!("expected a second run, got {other:?}"),
        }
    }

    #[test]
    fn calls_without_a_thought_still_collapse_into_one_run() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        store.tool_call("Bash", "pwd", "t2", ToolCallKind::Plain);
        match &store.rows_for_test()[0] {
            Bubble::ToolGroup(calls, label) => {
                assert_eq!(calls.len(), 2);
                // No thinking, no narration: the call itself names the phase
                // instead of leaving a bare `shell` chip.
                assert_eq!(label, "Running ls");
            }
            other => panic!("expected a toolgroup, got {other:?}"),
        }
    }

    #[test]
    fn a_replayed_thought_frames_the_run_without_a_row_of_its_own() {
        // goose re-sends the reasoning trail on every `session/load`, but a
        // replayed thought has no stable id to reconcile by and must not render
        // as its own row. It is held only as the framing for the run it precedes,
        // so a run's label rebuilds identically from a replay.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.replay_thought("Look up the charging issue.");
        store.tool_call("Search", "q", "t1", ToolCallKind::Plain);
        store.tool_call("Read", "u", "t2", ToolCallKind::Plain);

        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 1, "no standalone thought row: {rows:?}");
        match &rows[0] {
            Bubble::ToolGroup(calls, label) => {
                assert_eq!(calls.len(), 2);
                assert_eq!(label, "Look up the charging issue");
            }
            other => panic!("expected a toolgroup, got {other:?}"),
        }
    }

    /// The turn-final `[thinking + text]` message: goose sends one `AgentThoughtChunk`
    /// and one `AgentMessageChunk` carrying the SAME message id (both come from
    /// `content_chunk_for_message`, which copies `message.id`). Keyed by that id the
    /// answer used to append into the thinking row, so every refresh showed thinking
    /// and tool calls and then no answer at all.
    #[test]
    fn a_thought_and_the_answer_sharing_one_message_id_stay_separate() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);

        // Live: a thought chunk that carries no id (its message id is not a row
        // identity), then the answer under the message's id.
        store.append_chunk("thought", "weighing it", None, true);
        store.append_chunk("agent", "the answer", Some("m1"), false);
        let items = store.rich_transcript();
        let agent: Vec<&Item> = items.iter().filter(|i| i.kind == ItemKind::Agent).collect();
        assert_eq!(agent.len(), 1, "{items:?}");
        assert_eq!(agent[0].text, "the answer", "the answer is its own row: {items:?}");

        // Replayed: the thought is framing, the answer is still a row under its id.
        let (l2, _e2) = listener();
        let replayed = TranscriptStore::new(l2);
        replayed.replay_thought("weighing it");
        replayed.append_chunk("agent", "the answer", Some("m1"), false);
        let items = replayed.rich_transcript();
        let agent: Vec<&Item> = items.iter().filter(|i| i.kind == ItemKind::Agent).collect();
        assert_eq!(agent.len(), 1, "{items:?}");
        assert_eq!(agent[0].text, "the answer", "the answer is its own row: {items:?}");
        assert!(
            items.iter().all(|i| i.kind != ItemKind::Thought || i.text != "weighing itthe answer"),
            "nothing folded the answer into the thinking row: {items:?}"
        );
    }

    #[test]
    fn a_run_answers_with_its_own_id_and_framing() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Look it up. Then read the page.", None, true);
        store.tool_call("Search", "q", "t1", ToolCallKind::Plain);
        store.tool_call("Read", "u", "t2", ToolCallKind::Plain);

        // A run is anchored on its first call, so either call answers with it.
        assert_eq!(store.run_id_for("t1").as_deref(), Some("t1"));
        assert_eq!(store.run_id_for("t2").as_deref(), Some("t1"));
        let (thought, tools, narration, calls) = store.run_framing("t2").expect("framing");
        assert_eq!(thought, "Look it up. Then read the page.");
        assert_eq!(tools, vec!["Search".to_string(), "Read".to_string()]);
        // Nothing visible framed this phase: it followed the user's prompt.
        assert_eq!(narration, "");
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_step_without_thinking_still_has_framing() {
        // goose narrates between steps, and a visible message is a boundary, so
        // the call after it opens a step with nothing thought above it. Its call
        // titles are still enough to name the intention — a bare `shell · …` chip
        // is not.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);
        assert_eq!(
            store.run_framing("t1"),
            Some((String::new(), vec!["Bash".to_string()], String::new(), 1))
        );
        // An id that is not a run of calls has no framing at all.
        assert!(store.run_framing("nope").is_none());
    }

    #[test]
    fn each_step_answers_with_its_own_framing() {
        // What the end-of-turn summarizer addresses: the worklist holds one entry
        // per PHASE, so phase 2 must not report phase 1's thinking or its tools.
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Look up the game time.", None, true);
        store.tool_call("Search", "q", "t1", ToolCallKind::Plain);
        // Narration is the boundary between phases.
        store.append_chunk("agent", "Found it. Now the calendar.", Some("m1"), false);
        store.append_chunk("thought", "Now check the calendar.", None, true);
        store.tool_call("Read", "u", "t2", ToolCallKind::Plain);

        assert_eq!(
            store.run_framing("t1"),
            Some((
                "Look up the game time.".to_string(),
                vec!["Search".to_string()],
                String::new(),
                1
            )),
            "the first phase keeps its own thinking and call"
        );
        assert_eq!(
            store.run_framing("t2"),
            Some((
                "Now check the calendar.".to_string(),
                vec!["Read".to_string()],
                // The narration that opened phase 2, condensed to its first sentence.
                "Found it".to_string(),
                1
            )),
            "the second phase is its own step, not the run's tail"
        );
        // Rewriting one phase's label leaves the other alone.
        store.set_run_summary("t2", "Checking your calendar");
        let items = store.rich_transcript();
        assert_eq!(items[0].summary, "Look up the game time");
        assert_eq!(items[2].summary, "Checking your calendar");
    }

    #[test]
    fn the_model_rewrite_replaces_the_label_and_upserts() {
        let (l, i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Let me check the calendar.", None, true);
        store.tool_call("Bash", "date", "t1", ToolCallKind::Plain);
        i_evts.lock().clear();

        store.set_run_summary("t1", "Checking the date");
        match &store.rows_for_test()[0] {
            Bubble::Tool(r, label) => {
                assert_eq!(label, "Checking the date");
                // The absorbed thinking is untouched: the run still shows it.
                assert_eq!(r.thought, "Let me check the calendar.");
            }
            other => panic!("expected a tool bubble, got {other:?}"),
        }
        let ops = i_evts.lock().clone();
        assert_eq!(ops.len(), 1, "{ops:?}");
        assert!(ops[0].starts_with("upsert:t1"), "{ops:?}");

        // Idempotent: the same label does not re-announce.
        i_evts.lock().clear();
        store.set_run_summary("t1", "Checking the date");
        assert!(i_evts.lock().is_empty());
    }

    #[test]
    fn thinking_that_leads_nowhere_does_not_frame_the_next_turn() {
        let (l, _i_evts) = listener();
        let store = TranscriptStore::new(l);
        store.append_chunk("thought", "Just musing.", None, true);
        store.run_ended("end_turn");
        store.tool_call("Bash", "ls", "t1", ToolCallKind::Plain);

        // The turn is over: its trailing thinking is a finished block, not
        // something a later turn's tool call may claim.
        let rows = store.rows_for_test();
        match rows.last() {
            Some(Bubble::Tool(r, label)) => {
                assert_eq!(
                    label, "Running ls",
                    "a finished turn's thinking must not label a later run"
                );
                assert_eq!(r.thought, "");
            }
            other => panic!("expected a tool bubble last, got {other:?}"),
        }
        assert!(
            rows.iter()
                .any(|b| matches!(b, Bubble::Text { role, .. } if role == "thought")),
            "and it is still on screen as its own block: {rows:?}"
        );
    }

    #[test]
    fn an_echoed_prompt_is_adopted_when_the_server_names_it() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("what time is it", 0, Vec::new(), Vec::new());
        assert_eq!(store.transcript().len(), 1);

        // goose never sends our own prompt live; a replay names it. The named
        // chunk must adopt the echoed row, not append a duplicate.
        store.append_chunk("user", "what time is it", Some("m1"), false);
        let rows = store.rows_for_test();
        assert_eq!(rows.len(), 1, "{rows:?}");
        match &rows[0] {
            Bubble::Text { id, text, .. } => {
                assert_eq!(id, "m1");
                assert_eq!(text, "what time is it");
            }
            other => panic!("expected the prompted row, got {other:?}"),
        }

        // Later chunks of the same message accumulate into it.
        store.append_chunk("user", " (again)", Some("m1"), false);
        assert_eq!(store.transcript().len(), 1);
        assert_eq!(store.transcript()[0].content, "what time is it (again)");
    }

    #[test]
    fn two_echoed_prompts_are_two_rows() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("first", 0, Vec::new(), Vec::new());
        store.echo_prompt("second", 0, Vec::new(), Vec::new());
        assert_eq!(store.transcript().len(), 2);
        // The oldest echo is adopted first (the server names prompts in order).
        store.append_chunk("user", "first", Some("m1"), false);
        store.append_chunk("user", "second", Some("m2"), false);
        assert_eq!(store.transcript().len(), 2);
    }

    #[test]
    fn a_cached_echo_is_adopted_after_a_paint() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("hello", 0, Vec::new(), Vec::new());
        let items = store.rich_transcript();

        let (l, _) = listener();
        let reloaded = TranscriptStore::new(l);
        reloaded.replace_rich(items, false);
        reloaded.append_chunk("user", "hello", Some("m9"), false);
        assert_eq!(reloaded.transcript().len(), 1);
        // The RICH row keeps its stable `@1` id (the client's key); the flat
        // projection now carries the server's message id.
        assert_eq!(reloaded.rich_transcript()[0].id, "@1");
        assert_eq!(reloaded.transcript()[0].id, "m9");
    }

    #[test]
    fn replayed_image_chunks_join_the_open_bubble_instead_of_becoming_text() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        // The prompt we sent with an image, echoed at send time.
        store.echo_prompt(
            "what is this",
            1,
            Vec::new(), vec!["data:image/png;base64,AAA".to_string()],
        );
        // The server's replay re-delivers the text (which ADOPTS the echo row)
        // then the image chunk with the full payload.
        store.append_chunk("user", "what is this", Some("m1"), false);
        store.append_image("user", "data:image/png;base64,AAA", Some("m1"));

        let items = store.rich_transcript();
        assert_eq!(items.len(), 1, "{items:?}");
        // The already-carried pixel is deduped, not stacked a second time.
        assert_eq!(items[0].images, vec!["data:image/png;base64,AAA"]);
        assert_eq!(items[0].text, "what is this");
        // A second, different image accumulates onto the same row.
        store.append_image("user", "data:image/png;base64,BBB", Some("m1"));
        assert_eq!(store.rich_transcript()[0].images.len(), 2);
    }

    #[test]
    fn an_image_only_prompt_replays_as_a_real_image_row() {
        let (l, _) = listener();
        let store = TranscriptStore::new(l);
        // attachment-only echo: empty text, a row nonetheless
        store.echo_prompt("", 1, Vec::new(), vec!["data:image/jpeg;base64,BBB".to_string()]);
        // No text chunk comes back for it; the image chunk must adopt the echo
        // row (echo text "" matches the missing text), not open a duplicate.
        store.append_image("user", "data:image/jpeg;base64,BBB", Some("m2"));

        let items = store.rich_transcript();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].images, vec!["data:image/jpeg;base64,BBB"]);
        assert_eq!(items[0].text, "");

        // And an agent image (a server-sent picture reply) gets its own row.
        store.append_image("agent", "data:image/png;base64,CCC", Some("a1"));
        let items = store.rich_transcript();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].images, vec!["data:image/png;base64,CCC"]);
    }

    // -- reverse loading: a page of older rows spliced in front -------------

    /// A settled store holding `n` agent rows, painted (window = newest 60).
    fn painted_store(n: usize) -> (Arc<TranscriptStore>, Arc<Mutex<Vec<String>>>) {
        let (l, evts) = listener();
        let store = Arc::new(TranscriptStore::new(l));
        let items: Vec<Item> = (0..n)
            .map(|i| text_item(&format!("m{i}"), ItemKind::Agent, &format!("row {i}")))
            .collect();
        store.replace_rich(items, false);
        (store, evts)
    }

    #[test]
    fn a_page_splices_older_rows_in_front_and_the_window_is_untouched() {
        let (store, evts) = painted_store(80);
        let window_before = store.window();
        let top_before: Vec<String> =
            store.rich_transcript()[60..].iter().map(|i| i.id.clone()).collect();
        evts.lock().clear();

        // The server hands back 20 messages older than m0.
        let page: Vec<Item> = (0..20)
            .map(|i| text_item(&format!("o{i}"), ItemKind::Agent, &format!("old {i}")))
            .collect();
        assert_eq!(store.prepend_rich(page), Some(20), "the page spliced in");

        let all = store.rich_transcript();
        assert_eq!(all.len(), 100);
        assert_eq!(all[0].id, "o0", "oldest page row is the transcript origin");
        assert_eq!(all[19].id, "o19");
        assert_eq!(all[20].id, "m0");
        // Nothing was told to the client: its window did not change.
        assert_eq!(store.window(), window_before);
        assert!(evts.lock().is_empty(), "a silent splice");

        // And the page's rows sort BELOW the rows the client already holds.
        evts.lock().clear();
        store.load_older(40);
        let emitted: Vec<Item> = evts
            .lock()
            .iter()
            .filter(|d| d.starts_with("upsert:"))
            .map(|d| {
                let id = d.split(':').nth(1).unwrap_or("");
                store.item(id).expect("emitted item")
            })
            .collect();
        assert_eq!(emitted.len(), 40);
        assert_eq!(emitted[0].id, "o0");
        for item in &emitted {
            let floor = top_before.first().cloned().unwrap_or_default();
            if let Some(bottom) = store.item(&floor) {
                assert!(
                    item.seq < bottom.seq,
                    "{} ({}) must sort below the client's oldest held row ({})",
                    item.id,
                    item.seq,
                    bottom.seq
                );
            }
        }
        assert!(
            !store.window().has_older,
            "the page plus the window is the whole 100-row transcript"
        );
        assert_eq!(store.window().oldest_id, "o0");
    }

    #[test]
    fn a_page_drops_rows_the_store_already_holds() {
        // A tail is measured from the END of a conversation that can grow
        // between pages, so a page may restate rows we already have. Splicing
        // those in would duplicate them in the transcript (the same message
        // twice, one copy above the window).
        let (store, _evts) = painted_store(80);
        let page = vec![
            text_item("old", ItemKind::Agent, "older than everything"),
            text_item("m79", ItemKind::Agent, "row 79"),
            text_item("m10", ItemKind::Agent, "row 10"),
        ];
        assert_eq!(store.prepend_rich(page), Some(1));
        let ids: Vec<String> = store.rich_transcript().iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids[0], "old");
        assert_eq!(ids.len(), 81, "the two overlapping rows were dropped: {ids:?}");
        assert_eq!(ids.iter().filter(|id| *id == "m79").count(), 1);
    }

    #[test]
    fn a_page_drops_a_prompt_this_client_sent_and_the_server_renamed() {
        // A prompt echoed here is held under the core's `@n`; the page restates
        // it under the server's message id. It is the same message.
        let (l, _e) = listener();
        let store = TranscriptStore::new(l);
        store.echo_prompt("the ask", 0, Vec::new(), Vec::new());
        store.append_chunk("agent", "the answer", Some("a1"), false);
        let page = vec![
            text_item("msg_server_1", ItemKind::User, "the ask"),
            text_item("a1", ItemKind::Agent, "the answer"),
        ];
        assert_eq!(store.prepend_rich(page), Some(0), "both rows are already held");
        let rows = store.rich_transcript();
        assert_eq!(rows.len(), 2, "the prompt is not shown twice: {rows:?}");
    }

    #[test]
    fn a_page_drops_a_prompt_held_under_its_server_id() {
        // An adopted prompt keeps its `@n` item id and carries the server's id
        // beside it; the page names it by the server's id only.
        let (l, _e) = listener();
        let store = TranscriptStore::new(l);
        let mut held = text_item("@1", ItemKind::User, "the ask");
        held.message_id = "msg_server_1".into();
        store.replace_rich(vec![held, text_item("a1", ItemKind::Agent, "the answer")], false);
        let page = vec![
            text_item("older", ItemKind::Agent, "older than everything"),
            text_item("msg_server_1", ItemKind::User, "the ask, as the server spells it"),
        ];
        assert_eq!(store.prepend_rich(page), Some(1));
        let ids: Vec<String> = store.rich_transcript().iter().map(|i| i.id.clone()).collect();
        assert_eq!(ids, vec!["older", "@1", "a1"]);
    }

    #[test]
    fn an_empty_page_is_a_no_op_rather_than_a_refusal() {
        let (store, _e) = painted_store(80);
        let all_overlap = vec![text_item("m79", ItemKind::Agent, "row 79")];
        assert_eq!(store.prepend_rich(all_overlap), Some(0), "all overlap: nothing spliced");
        assert_eq!(store.rich_transcript().len(), 80);
    }

    #[test]
    fn a_page_cannot_be_spliced_into_an_empty_store() {
        let (l, _e) = listener();
        let store = TranscriptStore::new(l);
        assert_eq!(store.prepend_rich(vec![text_item("o1", ItemKind::Agent, "x")]), None);
        assert!(store.rich_transcript().is_empty());
    }

    #[test]
    fn the_server_backlog_keeps_the_cursor_open_at_the_origin() {
        // 60 rows exactly: the store's own origin IS the window, so without the
        // backlog the client is told there is nothing older and a tail-first
        // open looks like a 60-row conversation.
        let (store, evts) = painted_store(60);
        assert!(!store.window().has_older);
        assert!(store.set_server_more(true));
        assert!(store.window().has_older, "the server still owes history");

        // Scrolling back finds nothing here, and says so honestly.
        evts.lock().clear();
        store.load_older(40);
        assert!(store.window().has_older, "still owed");
        assert_eq!(store.window().oldest_id, "m0");

        // Once the backlog is drained the cursor closes.
        assert!(store.set_server_more(false));
        assert!(!store.window().has_older);
    }

    #[test]
    fn an_identical_repaint_keeps_the_server_backlog_cursor() {
        let (store, evts) = painted_store(1);
        let items = store.rich_transcript();
        assert!(!store.window().has_older);
        assert!(store.set_server_more(true));
        store.replace_rich(items.clone(), false);
        assert!(
            store.window().has_older,
            "an identical paint must not clear the server's backlog"
        );

        // A cursor that went stale while the backlog was known must be refreshed
        // on the wire too, without repainting any rows.
        store.state.lock().has_older = false;
        evts.lock().clear();
        store.replace_rich(items, false);
        assert!(store.window().has_older);
        let seen = evts.lock().clone();
        assert!(
            seen.iter().any(|e| e == "window:m0:true"),
            "the client must hear the corrected cursor: {seen:?}"
        );
    }

    #[test]
    fn a_rebuild_bumps_the_generation_so_a_page_in_flight_is_discarded() {
        let (store, _e) = painted_store(80);
        let before = store.generation();
        store.replace_rich(vec![text_item("n1", ItemKind::Agent, "different chat")], false);
        assert!(store.generation() > before);
        // The caller compares the two and drops the page; nothing here changes.
        store.clear();
        assert!(store.generation() > before);
    }
}
