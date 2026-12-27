# The transcript model

How a conversation is represented in the core and drawn by the clients.

> **One idea:** the core emits a single ordered stream of *rich items*, keyed by
> stable ids, in *windows*. The clients draw items; they never reconcile two
> streams, never rebuild on a "clear", and never re-render the whole history.

**Status.** Phases 1 and 2 are implemented; `core/CONTRACT.md` §3.5 is the
normative surface.

- **Core (phase 1):** `on_item` alongside the legacy events, the rich versioned
  cache, `rich_transcript()` / `item()` / `window()` / `load_older()`, and a
  stale-cache open that merges a bounded `replayTail`.
- **Core windowing:** the store keeps the whole transcript but emits only the
  newest `CLIENT_WINDOW` (60) items on a paint; `load_older` walks the window
  back from memory (no cache read, no wire call). A streamed text row is
  finalized with one authoritative `Upsert` when it ends.
- **Desktop (phase 2):** renders from `on_item` alone — id-keyed upsert /
  append / remove; scroll-back calls `load_older()` and prepends the batch. The
  legacy `on_transcript`/`on_stream` handlers remain only for usage and
  run-ended, and the client-side transcript buffer/reconciliation is gone.
- **Android (phase 3):** the same — `onCoreItem` maps items to `ChatMessage`
  rows keyed by item id (a ToolGroup expands to one `tool` row per call so the
  chat UI keeps grouping them), and the list asks for older items on scroll-back.
- **Every transport, one store (phase 4):** `SessionHub` keeps exactly one
  `TranscriptStore` per display session id, the main WebSocket's and every roam
  peer's alike. A per-store `SessionGate` paints (`on_item`, `on_usage`,
  `on_speak`) only while that key is displayed; a background session accumulates
  silently, is cached, and sets the drawer's green dot via `mark_new`. Both
  wires feed the one `session::dispatch` pipeline, so peer items are built by the
  same code and a peer chart/app survives promotion and restart. A peer differs
  only in dial/framing, reconnect budget, browse list and the
  `roam:<label>:<raw>` id namespace (which is also its cache key). Live text
  mints a stable id, Upserts once, then deltas; a replay that touches a row
  below the painted window is not emitted (the client does not hold it).

**Phase 4 (shipped).** The legacy channels are deleted: `on_transcript`,
`on_stream`, `TranscriptEvent` and `StreamEvent` are gone, and usage /
run-ended — the two things that are not transcript rows — have their own
`on_usage` / `on_run_ended` listener methods. The flat `Message` projection and
`transcript()` getter are in the core too. The provisional/supersede machinery is
still there because the merge anchors on an id or an adopted prompt rather than
merging by id in place; that is a separate, still-open change (see
`docs/CACHE_OPEN_AUDIT.md`, status note).

## ARCHIVE — Why we want to replace the current model

*Historical design rationale from before the item stream shipped. Kept for the
why, not as a claim about today's code.*

1. **Two overlapping streams.** The core emits `on_stream`
   (chunks/tool calls) *and* `on_transcript` (Append/Update/Clear) for the same
   content. Every client must reconcile them: desktop renders text from one and
   tools from the other; Android carries stashes, deferred commits and
   convert-in-place logic. Most transcript bugs live in that reconciliation.
2. **The canonical projection is lossy.** `Message` keeps text and a title, but
   not the row's kind, nor chart specs, tool inputs, toolgroup children, or
   MCP-app keys. Anything rebuilt from the cache — or the cache itself — degrades
   (an MCP-app dashboard returns as a plain "tool" chip).
3. **Load is all-or-nothing.** `session/load` streams the whole transcript and
   there is no cursor, so "show the recent part first" is impossible; a stale
   cache replays hundreds of messages from the top.
4. **Clients keep their own copies.** Desktop has its own transcript cache and
   does not even redraw from the core's store on `Clear`, so the core's cache
   frequently cannot be used at all.

## ARCHIVE — Goals

- **One stream.** The client applies ops to a keyed store. No dual-stream
  reconciliation, no stashes, no "clear and rebuild".
- **Full fidelity.** A chart stays a chart and an MCP app keeps its key across
  streaming, replay, cache, and restart.
- **Recent first, older on demand.** A cold open paints the newest window — from
  cache, or from a bounded tail fetched from the wire — and the rest arrives a
  page at a time, on demand and in the background, back to the origin.
- **Smooth streaming.** Text grows with O(chunk) appends, not O(message)
  re-emissions.
- **One implementation.** Desktop and Android run the same semantics; the core
  owns order, ids, and windows.

## ARCHIVE — Non-goals

- A backwards cursor on the wire. `goose serve` has none: paging is a growing
  trailing window (`_meta.replayTail`, see *Windowing*), so a page re-sends its
  overlap with the one before. It is cheap (measured: 1.8 MB and ~50 ms for a
  650-message session over loopback) and it needs no server change.
- Changing the ACP wire. This is entirely a core/client model.

## The model

### Items

An **Item** is the only unit the client knows. It is self-describing and
round-trips through the cache.

| kind | text | detail | output | app_key | calls | thought / summary |
|---|---|---|---|---|---|---|
| user / agent / thought / error | body | — | — | — | — | — |
| tool | title | tool input | tool result | — | — | the run's framing |
| toolgroup | — | — | — | — | children | the run's framing |
| chart | title | chart spec | — | — | — |
| mcpapp | title | app input | — | `<ext>\|<uri>` | — |
| file | the file's NAME | its MIME | — | — | — (`files[0]` is the reference) |

`id` is the server's `message_id` for text, or the `tool_call_id` for tool-ish
rows. A `toolgroup`'s id is its first child's id.

**A `file` row is a REFERENCE, not a payload.** It is emitted when a tool call
is `grouse-tools__attachment_share` (recognised from `_meta.goose.toolCall.toolName`
and the call's arguments — never from the model's prose), and its `files[0]` is
`{name, mime, bytes, path, sha256}` where `path` is the SERVER-side file. The
bytes are never in the item: a tool result carrying a blob is stored verbatim in
the session, re-sent on every replay and shown to the model (measured: a 1 MiB
PDF ≈ 350k context tokens), and the item is cached and replayed. A client fetches
on demand (`Core::fetch_file`, `on_file` for progress/outcome) and keeps the copy
under `<cache>/files/<digest16>-<name>`; a share row never joins a tool run, so a
shared file cannot be folded away into a collapsed chip.

**The core echoes the prompt it sends.** goose does not send a
`user_message_chunk` for a prompt *we* sent — the prompt next crosses the wire in
a later `session/load` replay (verified against a live serve). So without a local
copy the transcript, and the cache saved from it, holds no record of what was
asked, and a reopen that trusts the cache shows the replies with the questions
missing. `spawn_prompt` therefore appends the prompt to the store as a `user`
item — its text when it has one, and an empty caption for an attachment-only
prompt. Images ride the row as data URIs (`images`) and uploaded files as
records (`files`: name, MIME, bytes, server path, sha256) — the record is why a
bubble can name what it carried instead of saying "1 attachment".

**A replayed attachment is recovered, not lost.** goose stores the rendered
prompt, so a file comes back as its own link stub:

```
--- Resource link (not inlined) ---
{"name":"document 513.pdf","uri":"file:///workspace/attachments/d155-document513.pdf"}
---
```

The core splits that out at ingest (`attachments::split_links`): the stub leaves
the message text, the file becomes a `files` entry (name verbatim, MIME from the
name, `bytes: 0` = unknown), and the row renders as a card instead of a JSON
object. A text file is INLINED by goose (`# <path>` + a fenced copy), so a
replayed text attachment has no record — it shows as its contents, which is
exactly what was sent.

A `Tool` row may also carry `steps`: the child tool calls a SUBAGENT made under
a delegate (goose forwards them as `_meta.toolNotification`; subagent sessions
are not ACP-visible). A delegate is always its own top-level `Tool` row, never a
`ToolCall` inside a group (gh#60); a grouped `ToolCall`'s `steps` are empty.

**`seq` is the transcript position.** Clients MUST insert by it, never by
arrival: a prompt echo can land after the reply it prompted, and a page of older
rows drains in after newer ones. A `toolgroup` is one item but several client
rows, so each `ToolCall` carries its own `seq`; a wholesale paint re-stamps the
whole list in order.

A whitespace-only agent/thought message is **not** an item: goose emits the
assistant's text as `"\n\n"` between tool calls, and the core drops a chunk that
would open a bubble with only whitespace (whitespace folded into an already-open
bubble is kept — that is real intra-message spacing). Cache paints and replays
drop such rows too, so a stale cache cannot re-create an empty bubble.

### Step summaries

A run of consecutive tool calls collapses into a chip, and a chip labelled with a
bare count — "11 tool calls" — says nothing about what the agent was doing. So a
run is a **PHASE**: the calls between two visible messages. A turn therefore reads
as its intentions in order — "Checking your calendar for tomorrow", "Reconciling
the 3pm conflict", "Updating the CLI wrapper", then the answer.

- **`ToolCall.thought`** — the thinking that immediately preceded that call,
  absorbed from the `Thought` item it used to render as (which is dropped with a
  `Remove`). Thinking does **not** open a new step.
- **`Item.thought`** — the phase's thinking, joined (what the label was drawn from).
- **`Item.summary`** — the phase's one-line label. The provisional one comes from
  the thinking that opened it (first sentence, lead-ins like "Let me…"/"I'll…"
  stripped, capped). A full stop only ends the sentence when whitespace follows it,
  so an address or version ("TCP to 1.1.1.1:443", "rustls 0.23.43") is not cut in
  half. With no thinking, the narration that opened the phase is used; with
  neither, the call names itself ("Running git push origin main"), so a chip is
  never a bare `shell`.

A **visible message** ends a phase: the model's own narration, or your next prompt,
is where one loop stops and the next begins. Thinking that leads nowhere (no call
follows before the turn ends) stays a `Thought` item of its own, and the turn's end
seals it so a later turn's call can never claim it.

**Why narration and not thinking.** goose emits a burst of thinking before nearly
every call (a burst, a whitespace-only agent message `"\n\n"`, then the call,
repeated). Splitting on thinking therefore made one chip per call — a wall of chips
that read like a log rather than a sequence of intentions, which is what the
model-written label exists for. The narration is the model's own semantic boundary,
so it is the one used. A phase that grows past `MAX_PHASE_CALLS` (15) is split, so a
long silent loop still reads as a few chunks instead of one opaque chip. A delegate
call (`is_background_work`) is its own phase too: it never joins a run and closes
the run before it, so its child-call stream stays visible at top level (gh#60).

**The rewrite, while the turn runs.** The label above is *provisional*. The core
asks the model — on a **hidden session** (`_meta.hidden`, so goose's unlistable
`hidden` session type keeps it out of `session/list` and it can never appear as a
chat) — for one short line per phase, in the register of an INTENTION ("Checking
your calendar for tomorrow", not "The user is asking what time…"), and the answer
replaces the label with an `Upsert`.

- **The open phase is labelled too.** A silent loop keeps one phase open until the
  turn ends, so labelling only CLOSED phases meant the common case learned its name
  after `run_ended` — which read as the previous turn's summary arriving just as the
  next one started. Every call schedules a debounced pass (`LABEL_OPEN_DEBOUNCE_MS`,
  700 ms) for the phase it landed in; a phase is re-labelled at most
  `MAX_LIVE_LABELS` (3) times and never more often than `LABEL_MIN_GAP_MS` (1.5 s),
  so a 15-call loop costs a few requests, not fifteen. A pass that wakes after the
  turn ended does nothing: the end-of-turn pass owns the last phase then.
- **Closed phases** are labelled when the next one opens (debounced 800 ms), and
  the turn's end is the final sweep. A phase already labelled while the turn ran is
  rewritten only if it has GROWN since (the pass records the call count), so the
  last phase is not paid for twice.
- **The hidden session carries no extensions.** goose attaches every enabled
  extension (and its tool schemas) to a new session by default; on this box that
  made the first label of a session **99,674 input tokens and 55.7 s**. A label
  session is created with `_meta.enabledExtensions: []`, which brings the same
  request to ~2,300 tokens and under 3 s, and removes any chance of the hidden
  session calling a tool and waiting for an approval no client can answer.
- **The prompt carries the turn's request**, the phase's thinking (sampled one line
  per burst, so it sees the arc rather than the opening sentence), its tool titles,
  and the narration that opened it. The request is what lets a label say "checking
  your calendar for tomorrow" instead of naming a tool.
- **Labels are matched by position**, so a reply that skips, merges or renumbers an
  item would put the wrong line on the wrong chip. The reply is applied only when
  it covers every phase exactly once; otherwise the provisional labels stand.
- A phase that closes while a pass is in flight is queued, not dropped, and the
  queue keeps the NEWER framing for the same phase. Wherever the model does not
  answer, the provisional label stands. The hidden session is emptied after every
  request (`_goose/unstable/session/conversation/truncate`) so its context cannot
  grow turn on turn.
- **Labels follow the chat's own model.** The hidden summarizer session is pinned
  (provider, then model) to the provider/model the chat's config options report,
  and re-pinned in place when the chat picks another model — a bare hidden session
  would otherwise take the server default, which is not the chat's picker.
  **An operator can still pin a faster model** as an override: `GROUSE_LABEL_MODEL` /
  `GROUSE_LABEL_PROVIDER` on the goose host (read through
  `_goose/unstable/config/read`), same shape as the advisor's keys; either key set
  replaces the chat-model fallback. A few words from a small local model answer in
  tens of milliseconds where a cloud model costs a second or two — the difference
  between a chip that names itself while you watch and one that arrives after the
  turn.
- The work is skipped when the client turns it off (`set_run_summaries`), and the
  turn's phases are capped (`MAX_SUMMARIZED_STEPS`, 40) so an unusually long loop
  cannot turn this into a large request; phases past the cap keep their provisional
  label.

**The client draws one progress line.** While a turn runs, Android hides
"Grouse is thinking…" once the newest chip carries a label (the chip pulses even
between calls); desktop does the same with its "Grouse is working…" footer via
`MessageListModel.lastSummary`.

**Replay.** goose re-sends the reasoning trail on every `session/load`, but a
standalone replayed thought would double the trail and carries no stable id to
reconcile by (a merge cannot match it). It is therefore held only as the thinking
of the call that follows it, never emitted as a row: a run's label is *derived
from the replayed rows*, never persisted against a `tool_call_id` (which the
server re-assigns on every replay). Both fields round-trip through the cache, so
a reloaded chat keeps its labels and its loops.

### Ops

The core emits **one** op stream (`CoreListener::on_item`), replacing both
`on_stream` and `on_transcript`:

```
Reset   { session_id }          // the window is being replaced wholesale
Upsert  { item }                // insert or replace by id (system of record)
AppendText   { id, chunk }      // O(chunk) live text
AppendOutput { id, chunk }      // O(chunk) live tool output
Remove  { id }
Window  { oldest_id, has_older } // the client's pagination cursor
```

Rules:

- **Upsert is idempotent and authoritative.** Every item is eventually Upserted
  with its final state; deltas are an optimization. A client that drops a delta
  still converges on the next Upsert.
- **A fresh text row emits `Upsert` first**, then deltas; the contract
  (`core/CONTRACT.md` §3.5) settles this question, so a client may rely on the
  Upsert. Creating a stub for an unknown delta id is still harmless and is the
  documented fallback for a row delivered out of order.
- **Ops for items outside the client's window are ignored.** The core keeps
  them; they appear if the window grows.
- **Reset** happens only on a session switch or a cache miss that forces a full
  reload.
- **One paint per open.** Putting a chat on screen paints it once from what the
  core already holds (its cache, which every save and every page keeps in step
  with the in-memory store), before any wire
  round trip. The "identical paint is a no-op" rule holds only while the chat
  has stayed on screen (`TranscriptStore::client_painted`, cleared by
  `SessionHub::display` when the displayed chat changes). The replay behind it
  is held, and its release sends the DIFFERENCE from what the client showed
  when the hold began (`TranscriptStore::paint_changes`): a `Remove` per row
  that is gone, an `Upsert` per row that is new or changed, a `Window` only if
  the cursor moved. A catch-up that found nothing sends nothing. It falls back
  to `Reset` + window when the client showed nothing, or when its oldest row is
  no longer in the store.
- **A merged replay keeps the client's ids.** goose renumbers tool-call ids from
  `call_0` on every replay, so the replayed copy of an unchanged tool row has a
  new id. `end_merge` puts back every cached row the replay re-supplied
  unchanged (`same_content`: equal apart from ids, positions and the run
  label), so the delta does not churn rows that did not change.

### Speaking (the TTS stream)

Alongside `on_item`, the core emits `on_speak(text)` — a sanitized,
sentence-sized chunk of the assistant's **visible** text, ready for a TTS engine.
It is derived from the same text that feeds the agent bubbles, but:

- code fences and inline code are stripped (never spoken),
- markdown links read their text, images their alt,
- headings / bullets / emphasis markers are removed,
- chunks are cut at sentence boundaries *as the reply streams*, so speech can
  start before the turn ends; `on_run_ended` flushes the remainder.

One implementation lives in the core (`speak.rs`), so desktop and Android agree
on what gets spoken. Playback is the client's — an on-device engine today, an
optional streaming TTS backend later (the voice workstream). The stream is
independent of the transcript: a client that is not narrating a live turn simply
ignores it.

### Windows

The core holds the session transcript it has FETCHED, and emits only a window of
the most recent `CLIENT_WINDOW` items (60) plus any earlier batches the client
has asked for. Two sources back that window, in this order:

1. **the store** — everything this client has already fetched, cache included;
2. **the wire** — one page at a time, oldest-first, back to the conversation's
   origin.

- `window()` → `{ oldest_id, newest_id, has_older }`.
- `load_older(count)` → the next `count` items behind `oldest_id`, oldest-first,
  then a refreshed `Window`. Served from the store when it has them; a page is
  fetched when it does not.

#### Recent first: every load is bounded

A `session/load` carries `_meta.replayTail` — 1 for a settled, current cache
(the replay is discarded, it only binds the session), `REPLAY_TAIL` (100) for a
stale cache whose tail is merged, and `OPEN_TAIL` (80) when there is nothing to
paint. That last case used to be **unbounded**, so opening a chat this device had
not seen streamed its whole history, held it silently and painted 60 rows at the
end — measured on the Assistant thread as 4,221 messages before the first row.

The reply carries `_meta.replaySkipped`: the number of leading messages the
server withheld. Absent (or `0`) means the store now has the whole conversation;
anything else is a **backlog**, and it is what makes `has_older` true at the
store's own origin. `Core::note_backlog` records it and starts the background
fill.

#### Paging the wire

`load_older` at the origin with a backlog fetches ONE page:

- **The tail grows geometrically.** goose has no backwards cursor, so the only
  way to ask for older history is to ask for a LONGER trailing window. Each page
  asks for twice the last one, floored at the number of rows the client holds
  (rows are an upper bound on messages, because a message can split into a bubble
  per tool call) plus a page. Doubling keeps a 4,221-message conversation to
  seven pages and ~2× the transcript on the wire; the floor guarantees progress
  even when the conversation grew between pages. The overlap is dropped by item
  id.
- **The page lands in a scratch store.** Its rows arrive on the same notification
  stream the live chat uses, so `SessionHub::dispatch_store` routes that key's
  notifications to a throwaway store whose listener is a no-op. The transcript on
  screen is not touched until the page is complete, and a page that fails changes
  nothing at all.
- **It is spliced in FRONT, silently.** `TranscriptStore::prepend_rich` stamps the
  page's rows strictly BELOW every position the client holds (`SEQ_START` keeps a
  million-stamp headroom that each page moves down) so the client — which inserts
  by `seq` — prepends them in order. The client's window does not move, so it is
  told nothing: the rows appear when it asks for them.
- **Guards, each for a corruption it prevents:** a page never runs while a turn is
  in flight (its rows would go to the scratch store), while a replay owns the
  session, or while another page is in flight; a prompt sent during a page is
  PARKED (the chat is busy) and flushed when the page ends; the store's rebuild
  generation is captured before the page and compared at the end, so a paint that
  landed meanwhile discards the page; a page that makes no progress closes the
  cursor, and two failed pages close it until the next open.

#### The background fill

After a load that leaves a small backlog, the core walks it in one page per
`FILL_DELAY_MS` (600 ms) — but only while that chat is the one on screen and
idle, only while the backlog fits `FILL_MAX_BACKLOG`, and only while the next
page would ask for at most `FILL_MAX_TAIL`. It is a background reader, not a
sync: leaving the chat ends it, and the next open resumes from the cache. The
bound matters because the server has no backwards cursor: filling a huge thread
means re-streaming its whole history on the live wire, in a series of growing
replays (a 2,110-message replay measured 4.4 s). A live session that opened a
5,580-message Assistant thread then saw the next chat's `session/load` stay
unanswered for 30+ s; the fill's in-flight page is the likely blocker. Deeper
history is fetched on demand by `load_older` when the reader scrolls back.

#### The cache

The cache is the store's item list, so it absorbs what paging fetched. It also
records whether it reaches the origin (`complete`): a fresh, settled, PARTIAL
cache still paints (instantly) and still owes the server a page, and a complete
one does not page at all. A cache written before this field reads as incomplete
and costs one page, which then closes itself.

Cold open, end to end:

1. the cache paints instantly (`Reset` + the newest window + `Window`);
2. the load's bound-tail reply merges or replaces by id, ingested silently, and
   reports the backlog;
3. `load_older` (and the bounded background fill for a small backlog) fetches the
   history behind it, a page at a time, until the origin.

**The catch-up is ingested SILENTLY** (grouse#18). While the replay is in flight
the store takes every row but emits nothing; the load's completion paints the
newest `CLIENT_WINDOW` items once. Painting each replayed row as it arrived made
a reopen/refresh re-render the whole history from the first prompt, one row at a
time, and left the newest messages below the fold. A failed load releases the
hold *without* painting, so the provisional cache paint stays on screen (see
`open_session`'s contract in `core/CONTRACT.md` §3.2).

**A merge gap shows the newest tail, then fills in behind it.** When the replayed
tail starts past the cache (the chat gained more than `REPLAY_TAIL` messages since it
was cached), the tail is kept as the transcript and the cached rows in front of it are
dropped (`TranscriptStore::keep_merge_tail`). The tail is the newest part of the chat
and correct on its own; the reply's `replaySkipped` marks everything before it as the
server's backlog, which `load_older` pages in (the background fill does so only for
a small backlog). Until 2026-12-09 a gap cleared
the store and replayed the WHOLE session in one request — 4.4 s for 2,110 messages,
with a progress bar, and an empty or older chat when that request failed. A gap
whose load delivered no rows keeps the cache paint.

**Every page that lands is saved.** The next open paints from the cache, so history
the fill had paged in but not saved was painted away on a reopen and paged in again.
`Core::page` saves after each spliced page; the file's `complete` flag says whether
paging is finished.

**A suppressed load reports no progress.** A fresh-cache open discards the rows the
server replays (they are already on screen), and it used to announce `0 of N` first —
so every cached open flashed the client's loading bar for a replay that never painted
a row.

**A replay REPLACES the rows already held, it never appends onto them.** goose
re-assigns `tool_call_id`s from `call_0` on every replay, so a replayed row's id
does not reliably match the live row it restates; appending duplicates every
replayed row and collides tool ids. A cache paint is provisional (dropped
wholesale by the first replayed row), and the reconnect path arms that same drop —
the store holds the LIVE transcript across a drop, not a merge base. A PAGE is the
opposite and is safe to splice: it is strictly older than everything held.

**A merge anchors on identity, or on an adopted prompt.** A stale-but-settled
cache keeps its prefix and replaces its tail, and the anchor is the first replayed
row the cache can name. That used to be identity only — which, against this
server, meant almost never: goose's `replayTail` is turn-aligned, so the first
replayed row is a USER prompt, and goose sends no `user_message_chunk` for a
prompt a client wrote. The cache holds that row under the core's own `@n` key, so
the anchor id matched nothing, every open reported a gap, and the caller answered
it with a whole-session replay (the reload that re-downloads the chat). The
text-adoption path — a replayed prompt matched to the echo it already has — is now
the anchor too: the adopted row stays, the cached suffix behind it goes (the
replay re-supplies it), and `merge_overlap` is recorded. A gap is still reported
when the tail really does start past the cache; it keeps the tail (above).

## Types (as shipped)

These are the uniffi records/enums on the contract; the C ABI carries the same
shape as JSON. Field and variant lists here were generated from
`core/grouse-core/src/surface.rs` (`ITEM_FIELDS`, `CALL_FIELDS`, `STEP_FIELDS`,
`ITEM_KINDS`) at `f3585cf3`. **That file and the generated bindings are
authoritative** — this prose sketch is not a second inventory, and a new field
must be added there first.

```rust
pub enum ItemKind { User, Agent, Thought, Tool, ToolGroup, Chart, McpApp, File, Error }

pub struct SubagentStep { pub name: String, pub detail: String }

pub struct ToolCall {
    pub id: String,
    pub title: String,
    pub detail: String,   // tool input
    pub output: String,
    pub status: String,
    pub thought: String,  // the thinking that preceded THIS call
    pub seq: u32,         // position within the group
    pub steps: Vec<SubagentStep>, // delegate's child calls
}

pub struct UploadedFile { // a REFERENCE: no bytes in the transcript
    pub name: String, pub mime: String, pub bytes: u64,
    pub path: String, pub sha256: String,
}

pub struct Item {
    pub id: String,               // stable client key (server id or core @n)
    pub kind: ItemKind,
    pub text: String,             // body / tool-app-chart title
    pub detail: String,           // tool input / chart spec / app input
    pub output: String,           // tool result
    pub status: String,           // tool lifecycle
    pub app_key: String,          // McpApp: "<ext>|<uri>"
    pub calls: Vec<ToolCall>,     // ToolGroup children
    pub thought: String,          // Tool/ToolGroup: absorbed framing
    pub summary: String,          // Tool/ToolGroup: one-line label
    pub steps: Vec<SubagentStep>, // Tool: delegate's child calls
    pub attachments: u32,         // User: images + files on the prompt
    pub files: Vec<UploadedFile>, // User prompt files / File rows (references)
    pub images: Vec<String>,      // data:<mime>;base64,... URIs
    pub message_id: String,       // server's own id for a text row
    pub seq: u32,                 // transcript position; insert by this
    pub created: i64,             // server creation instant (epoch seconds)
}

pub enum TranscriptOp {
    Reset { session_id: String },
    Upsert { item: Item },
    AppendText { id: String, chunk: String },
    AppendOutput { id: String, chunk: String },
    Remove { id: String },
    Window { oldest_id: String, has_older: bool },
}
```

Contract surface:

- Listener: `on_item(op)`.
- Getters: `window()`, `item(id)`.
- Intents: `open_session(id)`, `load_older(count)`, `flush_caches()`.

## Caching

The cache becomes the rich item list, versioned, per session: `{ v, updatedAt,
items: [Item] }`. It is the source for

- cold-start paint of the recent window, and
- `load_older` when the cache reaches back far enough.

**Freshness is a message count.** The file's `updatedAt` field holds the
`session::freshness_token` (`messages:<n>`) the store was verified against, taken
from `_meta.messageCount` in `session/list` or `_goose/unstable/session/info` —
both report the same count, and it moves only when a message is persisted. The
server's two `updatedAt`s cannot be used: the list's is the last-activity time,
and `session/info`'s is the row's write time, which every `session/load` moves.

**A cache is only trusted as a *settled* revision.** A transcript saved while a
turn is in flight — or after it ended in error because the wire dropped
mid-stream — is written with an EMPTY stamp, so it can never compare equal
to the server's count and suppress the replay that would complete it. A
settled-but-stale cache merges a bounded tail; an incomplete one takes a
provisional paint and a replay big enough to replace what it painted.

**A session with a TURN IN FLIGHT is the exception, and it is absolute: nothing is
painted and the wire is only asked to BIND** (`PaintPlan::bind_only`). The server
persists a message when it *finishes*, so a replay can never contain the reply
being streamed — and a replay that replaces the store deletes it, along with the
stream id the rest of the reply is appending to. The store is the newest copy of
a live session, so an open repaints it (`repaint_window`) and binds locally
without a `session/load`: the connection streaming the turn is already attached
to the session, so the open only moves the core's active session id and
re-emits the chat's cached config. A load there was not just pointless — while it
answered, the suppression window it armed dropped every live chunk that arrived
for the session (gh#111). `refresh_session(id, Full)` honours the same rule: it
will not clear the store of a chat whose turn is live. This is why switching away
mid-reply and back keeps the reply (2026-11-21).

`cache v4` exists because a v3 file could carry a poisoned stamp over a truncated
transcript. `refresh_session(id)` forces the full replay on demand (the clients'
"reload chat" action).

Because items carry their kind and payload, restart fidelity is total: charts,
MCP apps, and tool groups survive untouched. The desktop's separate transcript
cache is deleted.

The cache key is the display session id: a main-wire chat caches under its bare
`sessionId`, a peer chat under `roam:<label>:<raw>`. The save policy is the
core's alone (`Core::save_cache_for`, reached by a peer through
`DispatchHost::cache_session`), and the paint decision is
`session::plan_paint` for both — so a peer chat cold-opens from its cached items
exactly like a main one instead of replaying its whole history over the wire.

## Threading and performance

- The core assigns no global order; order is the client's insertion order (new
  ops append, `load_older` prepends). Deltas are applied to the id's buffer.
- **Coalesce text/output deltas** (e.g. ~50 ms or every N chunks) so a fast
  model cannot flood the UI thread with ops; the final Upsert is exact.
- The core never re-emits the whole window for a single change; one edit is one
  op.
- The clients realize only what is on screen (desktop `ListView` with a bounded
  `cacheBuffer` and `reuseItems`, Android `LazyColumn`). The desktop used to keep
  every delegate realized to stabilise `contentHeight`; each `load_older` batch
  prepends 40 rows, so that grew the live set for the life of a session. Rows are
  recycled instead, and the view re-pins itself until the list reports `atYEnd`
  (the heights of pooled rows are estimates, not measurements).

## ARCHIVE — Client shape

*The planned client shape, kept for rationale. The shipped models are keyed by
item id and apply the same ops; their concrete classes are in each platform's
source, not here.*

Both clients reduce to the same small store:

```
items: Map<id, Item>
order: [id, ...]        // newest at the end
apply(op):
  Reset        -> items.clear(); order.clear()
  Upsert(i)    -> if i.id in items: items[i.id] = i
                  else: items[i.id] = i; order.push(i.id)
  AppendText   -> items[id].text += chunk
  AppendOutput -> items[id].output += chunk
  Remove(id)   -> items.remove(id); order.remove(id)
  Window       -> hasOlder = w.has_older; oldestId = w.oldest_id
render:
  for id in order: draw item by kind
onScrollNearTop: Mgr.loadOlder(50)   // once per Window, not per pixel
```

- **Desktop:** `MessageListModel` → `ItemModel` (upsert/remove/prepend). Tool
  groups, charts and MCP apps are just kinds in the delegate. The current
  text-from-transcript / tools-from-stream split disappears, as do the manager's
  convert-in-place and stash paths.
- **Android:** identical; `LazyColumn(reverseLayout)` triggers `loadOlder` at
  the top. `McpAppView`, `ChartView`, `ToolChipGroup` become kind renderers with
  no change to their internals.

### What the client-facing behaviours become

- *Recent-first open*: the cached window paints synchronously; the wire tail
  merges in. No top-to-bottom replay.
- *Scroll-back history*: `load_older`; items are prepended, scroll position is
  preserved (anchor by `oldest_id`).
- *Streaming*: `AppendText`/`AppendOutput` grow the item in place.
- *Charts / MCP apps / tool groups*: first-class kinds, identical live, replayed,
  and restored from cache.
- *Pinning / docking*: unchanged — the dock renders an item by kind.

## ARCHIVE — Migration

*The original phase plan, all of which has shipped except the deferred
id-merge change noted at the top. Kept as history, not as a to-do list.*

Each phase is shippable; the old path stays until the last client moves.

1. **Core API alongside.** Add `Item`, `TranscriptOp`, `on_item`, `window()`,
   `item()`, `load_older()`; build items from the existing bubbles; make the
   cache rich + bump `TRANSCRIPT_CACHE_VERSION`. The old `on_stream` /
   `on_transcript` / `Message` still drive today's clients.
2. **Desktop.** Replace `MessageListModel` with `ItemModel`; render kinds; wire
   `load_older`; delete the desktop transcript cache and the stream/transcript
   reconciliation in `manager.cpp`.
3. **Android.** Same store + `LazyColumn`; delete the stash/deferred-commit
   logic in `ConnectionManager`.
4. **Delete the old surface.** Remove `on_stream`/`on_transcript`, the flat
   `Message` projection, and the provisional/supersede/anchor machinery; update
   `core/CONTRACT.md` and `core/grouse-core/INTERNAL.md`.

Every transport carries the same items through the same store: `spine::Conn`
(WebSocket) and `roam::RoamPeer` (iroh) both hand their notifications to
`session::dispatch` and share one `SessionHub` store per display id, so a peer
needs no item code of its own and the merge/dedupe rules are "Upsert by id" once.

## Testing

- **Core:** the inline tests in `core/grouse-core/src/transcript.rs` cover the
  store's own op sequences and shaping — e.g.
  `a_provisional_live_transcript_is_replaced_by_the_replay`,
  `rich_snapshot_round_trips_through_the_store`,
  `a_paint_emits_only_the_window_and_load_older_walks_back`,
  `a_page_splices_older_rows_in_front_and_the_window_is_untouched` and
  `the_server_backlog_keeps_the_cursor_open_at_the_origin`.
- **Spine e2e (scripted server):** a stale cache asks for a bounded tail, merges
  by id, and never sends a full replay; a cache that cannot reach the start
  reports `has_older: false` and falls back to a full load.
- **Desktop:** `tst_manager::itemStreamDrivesTheModel` pins the item→row mapping
  (Reset, Upsert, Window, kinds and the finalizing markdown Upsert);
  `tst_messagelistmodel` covers deferred/coalesced row updates.
- **Android:** no `ItemStoreTest` exists — its JVM suite stays framework-free
  (parsers and wire framing); item-store semantics are covered on the core side
  by the `transcript.rs` tests above.

## Open questions

*Resolved and removed: "delta before Upsert?" — `core/CONTRACT.md` §3.5 requires
`Upsert` first for a fresh text row; see the Ops rules above.*

- **Coalescing rate.** Fixed ~50 ms timer vs. "every K chunks" vs. adaptive.
- **`has_older: false` UX.** A "Load entire conversation" button, or refuse to
  scroll past what is cached and say so?
- **Compaction.** If the server rewrites ids on compact, treat it as a `Reset`
  (new transcript), not a merge.
- **Export.** Serializes the full item list (superset of today's `Message`).
