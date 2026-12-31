# Grouse Core Contract

The API boundary between the Rust core and every thin native UI. This is the
single source of truth; the uniffi interface (and the desktop's mirror C ABI)
are generated from it. Read the monorepo AGENTS.md first.

**Model: stateful core.** The core owns the connection, the session list, the
active session's transcript, caches, reconnect/backoff, and remote-change
resync. UIs render state and send intents — they never reimplement client logic.

**Threading.** The core owns a tokio runtime on a worker thread. UI → core
intents are fire-and-forget (or short-blocking); core → UI events arrive on the
`CoreListener` callback. A UI must marshal events onto its own main thread, as
it does today.

**Two crates, one contract.**
- `grouse-core` — stable ACP (the durable surface).
- `grouse-unstable` — the goose-fork `_goose/unstable/*` shim, retired as GDK
  absorbs each feature. Exposed as a SEPARATE interface so it can be dropped
  without touching the stable contract.

---

## 1. Runtime model

```
UI (native)                    core (Rust, tokio)
  intent ───────────────────▶  enqueue / dispatch
  ◀────────────────── event    CoreListener callback
  getter ───────────────────▶  snapshot record (owned by core)
```

- **Intents** never return the result of network work; they change a state
  machine or queue a request. Outcomes arrive as events.
  **Known exception — the blocking-intent reality:** for operations where the
  UI cannot proceed without the reply, the core deliberately makes synchronous
  in-intent network RPCs on the calling thread. This covers `connect` (blocks,
  bounded, until ready) and the roam peer / `grouse-unstable` shim
  request/reply calls (cwd resolution, `session_info`/probe, `export`,
  tools/extension/config lists). These are bounded by the shared control-call
  timeout (`session::rpc_timeout`, 30s per non-prompt method) so a hung remote
  goose never pins the caller forever (S-RC-6); outcomes still also arrive as
  events where applicable. `session/prompt` is the exception with no timeout:
  its reply IS the turn's end. `session/load` is bounded separately and far more
  generously (`session::load_request`, `LOAD_TIMEOUT_SECS`, 10 min): a full
  replay of a long session can honestly take minutes, but an unanswered load used
  to hold that chat's load slot forever, so every retry queued behind it and the
  client showed a spinner with nothing to report. It now fails the open with a
  message the client can retry.
- **Events** arrive as typed methods on `CoreListener` (one per event family).
- **Getters** return immutable snapshots (`Record`s). They are cheap; the core
  is authoritative, the UI mirrors what events tell it and may re-read a
  getter to resync.

---

## 2. Connection & configuration

```rust
#[uniffi::record]
pub struct ServerConfig {
    pub host: String,          // hostname or IP, no scheme
    pub port: u16,
    pub secret_key: String,    // X-Secret-Key
    pub use_tls: bool,
    pub accept_invalid_certs: bool,  // true -> historical trust-all; false (default) -> WebPKI + hostname verify
    pub ca_cert_pem: Option<String>, // PEM CA(s) added to the verifier trust store (ignored when trust-all)
    pub cwd: String,           // absolute, must exist in the goose container
    pub auto_connect: bool,
    pub client_id: String,     // _meta.client, e.g. "grouse-desktop" | "grouse" | "grouse-cli"
    pub initial_recipe_id: Option<String>, // session/new recipeId for the fresh session
    pub initial_project_id: Option<String>, // requested Grouse project; emitted only as a proven grouse.project tag
}
```

The transport is INTERNAL to the core (WebSocket with `X-Secret-Key` header +
verifying TLS; the self-signed-tailnet downgrade is `accept_invalid_certs`,
defaulting to real verification; roam byte stream). The UI supplies only
`ServerConfig`/roam intents, never a socket.

```rust
#[uniffi::record]
pub struct EndpointCapabilities {
    pub goose_support: bool,
    pub session_list: bool,
    pub load_session: bool,
    pub session_delete: bool,
    pub protocol_version: u16,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}
```

---

## 3. Stable interface (`grouse-core`)

### 3.1 `Core` — intents (UI → core)

| Method | Params | Notes |
|---|---|---|
| `connect(config: ServerConfig)` | — | opens the WebSocket; `initialize`; then new-or-resume per §4 |
| `connect_resume(config, session_id)` | — | connect, and BIND `session_id` on the first handshake (no throwaway `session/new`): the cold start for a client that already knows which chat to show. Binding is also DISPLAYING — the cached transcript is painted and becomes the one the client sees |
| `connect_attach(config)` | — | **New 2026-11-22.** connect and bind **nothing**: no `session/new`, no `session/load`, no display change. The reconnect for a wire whose job is the CONNECTION while a chat this wire does not own is on screen (a roam peer's) or no chat is open at all — `session/list`, projects and My Day all work with no session bound, and the first `open_session` binds. Never use a resume here: resuming binds, which repaints the client's transcript with that chat (2026-11-22: a foreground reconnect naming the last MAIN chat replaced the roam chat on screen with it) |
| `disconnect()` | — | explicit close, no reconnect |
| `new_session(recipe_id: Option<String>, project_id: Option<String>)` | — | `session/new` with `_meta.client` + cwd and `recipeId` when given. Grouse project association is emitted only as `_meta.tags["grouse.project"]` after the endpoint proves filtered tag support; project creation fails closed otherwise and never emits legacy `projectId`. The project-memory toggle controls instruction application, not read-only project grouping. Fresh filtered session-list claims drive the directory, while `project-index.json` is only a compatibility/version hint. Assistant/thread sessions use the same tag-only association and Grouse-owned persona. The read side ignores legacy `projectId`; mode remains `unknown` until a complete filtered walk proves the complement |
| `open_session(session_id: String)` | — | `session/load` with the real cwd (core resolves it); a settled, matching cache paints authoritatively and suppresses the replay, a settled-but-stale one merges a bounded tail, an incomplete one repaints provisionally and takes a tail big enough to replace what it painted — and a session with a **turn in flight** paints NOTHING and takes a BIND-ONLY load (`_meta.replayTail: 1`), because the server cannot know the reply being streamed and a replay that replaces the store would delete it. The recent part paints first and history behind it is paged in (`load_older`, §3.5) |
| `refresh_session(session_id: String, mode: RefreshMode)` | — | routes by id: a `roam:<label>:<raw>` id reloads on its peer (`RoamPeer::open_session_with`, `force` honoured), anything else on the main wire. `RefreshMode::Quick` lets freshness decide (a settled, current cache suppresses the replay; a settled-but-stale one merges a bounded tail; an incomplete store still replays in full); `RefreshMode::Full` is a RELOAD: it deletes that session's cache file (transcript and tool cache — invalidation, not merely ignoring the stamp, so nothing can be merged from or re-saved out of a store known to be wrong), clears the painted transcript, takes a fresh BOUNDED tail from `session/load` (the recent part is authoritative on the first round trip; the history behind it is re-fetched from the server page by page), and reports it on `on_replay_progress`. A session with a **turn in flight** is the one thing a `Full` cannot improve on (the server has no copy of the reply being streamed), so its cache and store are NOT cleared and the live store is repainted instead. **One reload per session at a time**: a `Full` arriving while that session's replay is in flight is dropped, because a second one would clear the transcript again mid-rebuild. Either way the replay is ingested silently and ends in one windowed paint (grouse#18) |
| `list_sessions()` | — | refreshes `session/list` |
| `send_prompt(prompt: Prompt, expect: Option<SendExpect>)` | — | text/image/resource blocks; ONE path for both transports. Routes by `expect.session_id` (fallback: the displayed id) through `Core::owner_for`; an id the core has never opened is rejected instead of mis-routed. Queues per SESSION when that chat's owner is not ready or already has a turn in flight — a turn in another chat never blocks this one (turns are concurrent per session). Echoes the prompt once (`TranscriptStore::echo_prompt`) and finalizes in `Core::on_turn_ended` (run end, cache save with the incomplete-stamp rule, stamp re-baseline, per-session queue flush) |
| `cancel()` | — | `session/cancel` (notification) |
| `set_config_option(config_id: String, value: String)` | — | any session config option reported by the server. Select values remain strings; an option whose ACP `kind` is `boolean` is written as `type: "boolean"` with a JSON boolean `value` (`"true"`/`"false"` at this FFI boundary), and invalid boolean text is rejected with an advisory |
| `rename_session(session_id, title)` / `archive_session` / `unarchive_session` / `delete_session` | — | re-list after |
| `roam_connect(card, label)` | — | parallel peer (see §6) |
| `roam_disconnect(label)` | | |
| `roam_network_changed()` | — | the device's network changed or the app was foregrounded: re-check the shared roam endpoint, end every peer's re-dial backoff, and restart a dial still in flight after 3 s (§6). Dials nothing that is connected or closed |
| `roam_open_session(label, session_id)` | | |
| `set_features(enabled)` / `features()` | — | master Grouse boundary; OFF is a plain Goose client |
| `set_grouse_tools(enabled)` / `grouse_tools_enabled()` | — | versioned grouse-tools MCP gate (ABI 35): files, push and client-initiated contract calls. Default ON; OFF refuses transfer/calls explicitly and never drops attachments silently |
| `set_projects_enabled(enabled)` / `projects_enabled()` | — | opt-in project memory/instructions gate (ABI 36); default OFF. The effective path also requires the master and grouse-tools switches |
| `project_sessions(project_id)` / `apply_project_instructions(session_id, project_id)` | — | enumerate the latest server-derived project directory and best-effort keyed instruction fan-out only after server-side tag-association proof; ABI 37/38 |
| `set_assistant_stack(enabled)` / `assistant_stack()` | — | My Day/threads subswitch, also requiring the master and grouse-tools switches |
| `tasks_refresh()` | — | My Day (§3.6): open items, the done tail and handed-over tasks arrive in ONE `on_tasks` |
| `activity()` | → `Vec<ActiveWork>` | §3.7: the chat's work lanes — delegate/sub-agent runs only (deliberate background work), oldest first. An ordinary call, even one still in flight, is the transcript's business, not a lane. Print `outcome`, not `status`: a delegate's call completes its ack in a second while the child works, and `cancelled` is set when the turn that fired it was stopped. A getter over the transcript the core holds (no network, no extra state), so it answers for a roam chat and a replayed one alike |
| `tasks_paint()` | → `bool` | My Day from the DISK CACHE, marked `cached: true` on `on_tasks`; `false` when there is none. Called on every open, before (and independently of) `tasks_refresh`, so the tab is never blank while four round trips run — and is filled at all when there is no wire |
| `task_close(id, state, resolution)` | — | `state` is `done` \| `dropped` \| `expired`; `resolution` is the one line that keeps the next briefing from re-raising it |
| `task_snooze(id, until, reason)` | — | `until` is an ISO instant |
| `task_react(id, reaction)` | — | `acted` \| `dismissed` \| `wrong` \| `muted` — assistant-state's only learning signal |
| `open_thread(label)` | — | §3.6: open that area's own conversation, creating it the first time. The label→session map lives on the SERVER (`assistant-state`'s `thread_sessions`), so two clients reach the SAME chat instead of each minting one |
| `current_thread_label()` | → `String` | the label of the conversation on screen ("" when it is not a thread chat) — a getter, so a client needs no private copy of the map |

**Which connect on reconnect (2026-11-22).** A client chooses from what is on
screen: if the displayed session is MAIN-owned, `connect_resume(config, id)`;
if a roam-`roam:<peer>:…` session is displayed, or NO session is displayed,
`connect_attach(config)` — attach whenever there is no main-owned session to
resume. `connected()` (not `ready()`) is then "may I reuse this wire?" for
`session/list`, projects and My Day; `ready()` stays false until a session is
bound. Resuming merely because a wire came back binds and repaints the last main
chat, which replaced the roam chat the reader was actually looking at.

### 3.2 `CoreListener` — events (core → UI), one method per family

The authoritative callback inventory is `core/grouse-core/src/surface.rs`
(`LISTENER_EVENTS` / `LISTENER_SIGNATURES`, signature-checked against the trait
by `scripts/check-parity.py`) plus the generated uniffi bindings. The excerpt
below is **illustrative** and carries rationale only; a hand-maintained list
has lagged the trait before, so do not treat it as complete.

```rust
#[uniffi::export(callback_interface)]
pub trait CoreListener {
    fn on_status(&self, status: ConnectionStatus);
    fn on_sessions(&self, sessions: Vec<SessionSummary>);
    fn on_item(&self, op: TranscriptOp);                   // the rich item stream (§3.5)
    fn on_usage(&self, used: i64, size: i64, cost: f64, currency: String); // context window + cost
    fn on_run_ended(&self, session_id: String, stop_reason: String); // a turn finished
    // A sanitized, sentence-sized chunk of the assistant's visible text, ready
    // for a TTS engine (see docs/TRANSCRIPT_MODEL.md "Speaking"). Emitted as
    // the reply streams and on the finalizing flush, so a conversation loop can
    // speak before the turn ends; a client not narrating a live turn ignores it.
    fn on_speak(&self, text: String);
    fn on_config(&self, options: Vec<ConfigOption>);
    // PermissionRequest also carries `session_id` (the DISPLAY id, so a
    // `roam:<label>:<id>` approval is never answered on the main wire) and
    // `owner: String` ("main" or a roam peer's bare label). Both ride in the
    // record, so the callback arity is unchanged.
    fn on_permission_request(&self, request: PermissionRequest);
    fn on_session_touched(&self, session_id: String, title: String, updated_at: String);
    fn on_projects(&self, projects: Vec<ProjectSummary>);
    // The live turn's run id for a session (session_info_update
    // _meta.goose.activeRunId); empty run_id = the run ended. The steer key:
    // a UI holds it to inject mid-turn input via GrouseUnstable::steer.
    // Also emitted for a run found by a session/info probe on open: one that
    // another connection started. goose streams nothing of it here, so the core
    // polls session/info until the run is gone, merges the saved tail, and then
    // emits the empty run_id and on_run_ended itself (src/followed_run.rs).
    fn on_active_run(&self, session_id: String, run_id: String);
    // Slash commands the server can execute right now (available_commands_update).
    fn on_commands(&self, commands: Vec<String>);
    // An open/resume FAILED and nothing was substituted: `session/load` was
    // rejected for `session_id` (stale/archived), or no connection config
    // existed to attempt it with. The core binds NO session for it and repaints
    // nothing — the client decides to retry the open or to start a fresh chat
    // explicitly with `new_session`. An answer to an intent, so it is not gated
    // by which chat is on screen (grouse#19).
    fn on_session_open_failed(&self, session_id: String, message: String);
    // The positive answer to a successful open/resume/peer-open: the session is
    // bound and displayed. The pair is complete — a paint, a `Window` or a
    // `Ready` is NOT an open answer (a background fill sends those too), so a
    // client no longer needs a watchdog or a rollback snapshot to guess one.
    fn on_session_opened(&self, session_id: String);
    // My Day (§3.6): assistant-state's task lists as one JSON document,
    // `{"open": [...], "done": [...], "errors": {section: message}}`. Emitted
    // for every refresh and after every task action — never mid-turn, because
    // none of these calls runs a model.
    fn on_tasks(&self, tasks: String);
    // `open_thread`'s answer: the conversation a thread's chat lives in, once the
    // label is resolved (from the map, or after minting one). The CLIENT opens it
    // — binding a chat is its own `session/open` path, with its turn state, tools
    // and title. The core must NOT bind it: a switch it performed arrived as a
    // `Ready` for an id no client had asked to display, every late-Ready guard
    // refused it, and the tap left the reader in the previous chat while the
    // thread panel showed an area that was not on screen (2026-11-04).
    fn on_thread_ready(&self, label: String, session_id: String);
    // A FULL replay's progress: `loaded` messages ingested so far, `total` the
    // session's `messageCount` as the server last reported it (0 = unknown), and
    // `done` once when the replay ends — the clients' reload bar, and a terminal
    // event so none of them has to infer completion. Emitted ONLY for a replay
    // the client is waiting on, i.e. one with nothing of the chat on screen (no
    // cache, an incomplete cache, or a `Full` reload). A replay behind rows already
    // painted — a fresh cache's bind, a stale cache's merge catch-up — emits no
    // progress at all, not even `done`: a client must not show a loading bar for
    // an open whose transcript is already on screen.
    fn on_replay_progress(&self, session_id: String, loaded: i64, total: i64, done: bool);
    // A SHARED file's download (server -> client). Keyed by the SERVER-side
    // `path` — the same value in an `ItemKind::File` row's `files[0].path` — so
    // several rows can fetch at once and a reopened chat has no request order to
    // reconstruct. EVERY variant also carries `session_id` (the DISPLAY id the
    // fetch belongs to — never re-derive the owner from the path) and
    // `request_id` (the correlation id of this fetch; empty today because the
    // core has no per-fetch id yet, reserved so a client need not re-key on a
    // future protocol change). Shapes:
    // `Progress { path, name, received, total, session_id, request_id }`,
    // `Saved { path, name, mime, bytes, local_path, session_id, request_id }`,
    // `Failed { path, name, message, session_id, request_id }`.
    fn on_file(&self, event: FileEvent);
}
```

The desktop C ABI mirrors this table field-for-field as `GrouseCoreListener`.
`on_session_opened` was appended at the END and bumped the ABI to **18**;
**19** changed only record shapes (§5.5). **20** appends two more slots at the
END — `on_recipe_params_request` (`owner_json, request_id, parameters_json`)
and `on_elicitation_request` (`owner_json, request_id, schema_json`) — because
the unstable form callbacks now carry the owner and the request id needed to
answer them (§5). **31** extends `on_elicitation_request` with a fourth
argument, `session_id` (the display chat id the form belongs to); the slot
position is unchanged but its arity is not, so the desktop and core must bump
`grouse_abi_version()` together. **35** adds `grouse_set_grouse_tools`,
`grouse_grouse_tools_enabled` and `grouse_unstable_install_grouse_tools_stdio`
(the settings gate and connected-server install); no listener slot changed.
The legacy single-payload slots stay in place for offset stability but are not fired.
**39** adds `grouse_capabilities(session_id)` for the read-only per-endpoint
`EndpointCapabilities` snapshot; no listener slot changed. Slots are never inserted: a client built for an older ABI would call every
later callback with the wrong arity, so `grouse_abi_version()` is a hard gate.

**A reload invalidates; a refresh merely asks.** `RefreshMode::Quick` trusts a
settled cache and merges a bounded tail, which is right for an open and useless
for a transcript known to be wrong. `Full` therefore deletes the session's cache
files before loading, so the rebuild starts from nothing: the client shows an
empty chat and a progress bar (`on_replay_progress`) rather than a stale
transcript that could be merged into. It is single-flight per session — while
that session's replay is in flight, another `Full` for it is dropped — and the
progress is counted in MESSAGES (distinct message ids the replay ingested), so
the number is comparable with the server's `messageCount` instead of counting
chunks a message arrives as many of.

**A failed open never substitutes a session** (grouse#19). `open_session`/
`refresh_session` either load the requested session or report
`on_session_open_failed`; they never leave a different (fresh, empty) session
bound in its place, and a failed load leaves its owner with **no** session
bound (`active_session_id()` → `None`; the displayed key in `SessionHub` is
still the requested chat, so its painted rows stay on screen). The store keeps
whatever the client's cache painted for the requested session — it stays
provisional, so it can never suppress the replay of a later successful load —
and no turn can end for a session nothing is bound to, so `save_cache_for`
cannot re-stamp a cache the open never confirmed.

**An open has two answers, both keyed by session id.** `on_session_opened(id)`
means the requested session is bound and displayed; `on_session_open_failed(id,
message)` means nothing was bound and nothing was substituted (grouse#19). The
event fires for main, resumed and roam opens and is a direct answer to the
intent — a client must not infer it from `Ready`, an `Upsert`, a `Window` or
`active_session_id()`, all of which also happen for replay paging or a
background fill. A client's pending-open watchdog, rollback snapshot and
loading bar can be released by these two events alone.

**An open paints once, immediately; the load behind it sends only what changed**
(grouse#18, 2026-12-09). A chat put on screen is painted in full from what the core
already holds — `Reset` + the newest `window()` items as `Upsert`s + `Window` — before
any wire round trip, whether or not those rows equal what the client last showed
(the client was showing another chat). While the `session/load` replay is in flight
the store ingests every row silently; when it ends the client receives the
DIFFERENCE from that paint: `Remove` for rows gone, `Upsert` for rows new or changed,
a `Window` only if the cursor moved, and nothing at all for an unchanged chat. It
falls back to one full repaint when the client showed nothing, when the oldest row it
showed is gone, or when the difference would exceed three windows. A merge gap (the
chat moved on by more than the replayed tail) repaints once with the newest tail and
pages the history behind it in silently. A failed load releases the hold without
painting, leaving the cache paint in place.

What a client does with it: paint every `Reset`…`Window` as ONE frame (buffer the
rows, keep each row's view key across a `Reset` of the same chat), restore the
reader's place on the chat's first paint, and move nothing on `on_session_opened` —
that answer can arrive seconds after the rows, and it says the session is bound,
not that the list should scroll. A loading indicator belongs to `on_replay_progress`
(nothing on screen yet) or to an open that has painted nothing after a short delay;
a cached chat paints within milliseconds, so a spinner on every tap is a flash.

### 3.3 State getters (snapshots the UI may read)

- `status(): ConnectionStatus` — `Disconnected | Connecting | Ready | Syncing | Error(String)`. `Alert(String)` is the advisory variant: a one-off control-path failure (e.g. a `session/set_config_option` the peer refused, emitted when a provider/model pick never lands) delivered with the connection otherwise untouched — clients surface it as text only and must NOT treat it as the wire being down.
- `ready(): bool`
- `connected(): bool` — **New 2026-11-22.** the MAIN wire's handshake completed, session or not.
  `ready` (below) is the narrower question; a wire brought up by
  `connect_attach` is `connected` and not `ready`, and a client asking "may I
  reuse this connection instead of dialling again?" wants this one.
- `active_session_id(): Option<String>`
- `sessions(): Vec<SessionSummary>` — carries the full session metadata the
  UIs render: id, title, updated_at, last_message_snippet, project_id,
  message_count, model, has_recipe, plus `archived` (set from the server's
  `_meta.archivedAt`; `session/list` has no archived filter, so the flag —
  not a drop — is how a UI distinguishes archived chats and restores them via
  `unarchive_session`).
- `session_owner(session_id: String): SessionOwner` — **New 2026-11-23.** which
  connection owns a DISPLAY id: `SessionOwner { kind: String, label: String }`,
  where `kind` is `"main"` or `"roam"` and `label` is the peer's connection-card
  label (empty for main). This is the core's own routing answer — the same
  prefix resolution `owner_for` uses — so a client never re-parses
  `roam:<label>:<id>` to decide where a session-bound intent goes. An unknown
  or vanished peer still reports `kind: "roam"` with the label recovered from
  the id, never a false `"main"`. C ABI: `grouse_session_owner`.
  A roam label is client-chosen but **cannot contain `:`**: `roam_connect`,
  `roam_new_session*` and `roam_new_session_in` reject blank, padded or colon-bearing
  labels, because display ids are `roam:<label>:<id>` and a colon in the label
  would let two peers address the same id. Owner resolution uses the **longest
  KNOWN label prefix** (which still covers legacy nested labels); with no peer
  known, the first component is the label and the remainder — colons included —
  is the wire id. Splitting on the LAST colon, or assuming labels may contain
  `:` (§6), misroutes an intent to a peer that does not exist.
- `all_sessions(): Vec<SessionSummary>` — **New 2026-11-23.** one snapshot of
  every known session, main wire plus every connected roam peer, with the
  client-side `roam:<label>:` ids already applied and duplicates resolved in
  favour of the main list. This is the list a sidebar renders; `sessions()`
  remains the main wire's raw list for the cases that need it, and
  `on_roam_sessions` remains the incremental notification. C ABI:
  `grouse_all_sessions`.
- `transcript(): Vec<Message>` — the accumulated active-session transcript
- `rich_transcript(): Vec<Item>` — the same transcript as rich items (§3.5)
- `item(id): Option<Item>` — one item by id
- `window(): TranscriptWindow` — the pagination cursor and cache-state report
- `capabilities(session_id: String): EndpointCapabilities` — read-only negotiated
  capabilities for the session's owning endpoint (empty id selects the main wire);
  C ABI `grouse_capabilities(session_id)`, ABI 39. Clients use it to hide or disable
  Goose-only and unsupported history controls without affecting basic ACP chat
- `config(): Vec<ConfigOption>` — carries id, value, name, `kind`, and the
  choices list for dropdowns (empty on the config_option_update path; the schema
  has no choices there). `kind` is `select`, `boolean`, or `unknown`; an empty
  choice list never implies boolean. The additive JSON `kind` field remains ABI
  41: no symbol or listener signature changed, and clients default a missing
  field to `unknown`. Per-session replies update only their owning chat's cached
  options and repaint the picker only while that chat is displayed.
- `load_older(count: u32)` — an **intent**: extend the window backward by
  `count` items. The store is served first; at its origin the core fetches ONE
  page of history from the server (`_meta.replaySkipped`, §3.5) and then serves
  the batch. Outcomes arrive as `on_item` ops; a client that asked is always
  answered by a `Window`, including when the page failed or there was nothing
  more.
- `assistant_project(): String` — the project slug thread chats are filed under
  (§3.6), for a client's `new_session` call. The C ABI spelling takes no handle
  (`grouse_assistant_project()`): it is a constant of the core's own list filter.

### 3.4 (removed) the flat stream enum

The old `on_stream` / `StreamEvent` channel is gone (docs/TRANSCRIPT_MODEL.md
phase 4). Every transcript row — text, tool call, tool update, chart, MCP app —
arrives on `on_item` (§3.5); the two things that are not transcript rows have
their own methods: `on_usage` and `on_run_ended`.

`ToolCallKind` survives as the wire-derived kind (`Plain | Chart(spec) |
McpApp { app_key, uri, extension, input }`) that the core maps into an `Item`.

**Late MCP-App hydration.** goose attaches `_meta.goose.mcpApp` to the COMPLETING
`tool_call_update`, not the `tool_call` frame (the tool's `ui://` resource only
resolves after the call ran). The core then emits an `Upsert` carrying
`kind = McpApp` for the SAME `tool_call_id`, which clients apply as an in-place
update (match on `tool_call_id`) — appending blindly duplicates the row. A
second promotion of the same id is a core-side no-op.

### 3.5 Rich items (the transcript model, phase 1)

`docs/TRANSCRIPT_MODEL.md` is the design. `on_item` is the ONLY transcript
channel; the legacy `on_transcript` / `on_stream` surface is deleted.

```rust
pub enum ItemKind { User, Agent, Thought, Tool, ToolGroup, Chart, McpApp, File, Error }

pub struct SubagentStep { name, detail }

pub struct ToolCall { id, title, detail, output, status, thought, seq, steps }

pub struct Item {
    id: String,          // message_id (text) / tool_call_id, or a core "@n"
    kind: ItemKind,
    text: String,        // body / tool-app-chart TITLE
    detail: String,      // tool input / chart spec / app input
    output: String,      // tool result
    status: String,      // tool lifecycle
    app_key: String,     // McpApp: "<extension>|<uri>"
    calls: Vec<ToolCall>,// ToolGroup children (each with its own `seq`)
    thought: String,     // Tool/ToolGroup: the run's thinking, joined
    summary: String,     // Tool/ToolGroup: the run's one-line label
    steps: Vec<SubagentStep>, // Tool: a delegate's child calls (bounded)
    attachments: u32,    // User: how many images/resources rode the prompt
    images: Vec<String>, // image pixels as data URIs ("data:<mime>;base64,...")
    seq: u32,            // transcript position; clients insert by this
}

pub enum TranscriptOp {
    Reset  { session_id: String },      // the window was replaced wholesale
    Upsert { item: Item },              // insert or replace by id (authoritative)
    AppendText   { id: String, chunk: String },
    AppendOutput { id: String, chunk: String },
    Remove { id: String },
    Window { oldest_id: String, has_older: bool, cached: bool },
}

pub struct TranscriptWindow { oldest_id: String, newest_id: String, has_older: bool, cached: bool }
```

Rules:

- **`Upsert` is idempotent and authoritative**; the `Append*` ops are O(chunk)
  streaming shortcuts, so a dropped delta still converges on the next `Upsert`.
- **A fresh text row emits `Upsert` first**, then `AppendText` deltas. The
  stream's end (a new bubble, a tool call, or the turn ending) emits one
  authoritative `Upsert` with the final text — so a client renders markdown a
  single time, never per chunk. A live tool output emits `AppendOutput`; the
  completion update emits `Upsert`.
- **`Window` is the pagination cursor and cache-state report**: `cached` is true
  when the visible rows came from the on-disk cache and have not yet been settled
  by an authoritative replay or live mutation. Clients may show a small cached /
  updating indicator; it clears on the next authoritative `Window` or live row.
- **`Window` is the pagination cursor**: `oldest_id` is the oldest item the core
  has emitted and `has_older` says whether `load_older` can still produce more.
- Rich items make the cache and any rebuild lossless: a chart keeps its spec, an
  MCP app keeps `app_key`, a toolgroup keeps its children. `TRANSCRIPT_CACHE_VERSION`
  is bumped so a pre-rich cache reads as absent and is rewritten by the replay.
- A **cache paint** rebuilds the store from rich items and emits `Reset` + the
  newest `WINDOW` (60) items + `Window`. The **store keeps the whole transcript**
  (the cache and the legacy flat projection are unaffected); only the item
  stream is windowed, so a long chat does not realize every delegate on open.
  A `session/load` replay then continues the same id-keyed stream.
- `load_older(count)` walks the window back over the store's rows — no cache
  read. When the store's own origin is reached it still reports `has_older: true`
  if the SERVER holds history this client has not fetched (the backlog the last
  `session/load` reported in `_meta.replaySkipped`), and the next `load_older`
  fetches ONE page of it. goose has no backwards cursor, so a page is a LONGER
  trailing window (`replayTail` grows) whose overlap is dropped by item id; the
  rows are spliced in FRONT of the store, stamped below every position the
  client holds, and the client is told nothing until it asks for them — its
  window does not move. Once both the store and the server are exhausted,
  `has_older` is `false`.
- **The core echoes the prompt it sends.** goose does NOT send a
  `user_message_chunk` for a prompt WE sent — the prompt next crosses the wire in
  a later `session/load` replay (verified against a live serve). Without a local
  copy the core's transcript, and the cache saved from it, holds no record of
  what was asked, so a reopen that trusts the cache shows the replies with the
  questions missing. `spawn_prompt` therefore appends a pure-text prompt to the
  store as a `User` item. Attachments are the exception: `Item` has no image
  field, so an attachment prompt stays the CLIENT's own local echo.
- **A run IS the loop** (issue #13). Everything the model thought and did between
  two visible messages is ONE `toolgroup` item, with the loop inside it: each
  `ToolCall` carries the `thought` that immediately preceded IT (absorbed from the
  `Thought` row, which is dropped with a `Remove`), so an expanded run reads
  think → act → think → act. A thought therefore does NOT split a run — the model
  thinking between two calls is the same loop, so a 20-call loop is one row, not
  twenty. A **visible message** (the model's narration, or your next prompt) is
  what ends a run. `Item.thought` is the run's thinking joined, and `Item.summary`
  its label, derived from the first thinking it saw; both are empty when a run has
  nothing to draw on and the client then falls back to the call titles. Thinking
  that leads nowhere stays a `Thought` item of its own, and the turn's end seals
  it so a later turn's call can never claim it. **A delegate call is never part of a
  run** (gh#60): it is its own top-level `Tool` row and a phase boundary on both sides,
  so its live child `SubagentStep`s are not buried inside a collapsed chip.
- **The label is rewritten by the model at the end of a turn.** `summary` as the
  store sets it is provisional; after the turn the core asks the model for one
  short line per run and replaces the label with an `Upsert`. The request runs on
  a **hidden session** (`session/new` with `_meta.hidden` — goose's `hidden`
  session type is not listable, so it can never appear as a chat), is emptied
  after every use (`_goose/unstable/session/conversation/truncate`), and is one
  inference per turn that never delays a reply. `set_run_summaries(bool)` /
  `run_summaries()` toggle it (on by default); with it off, or wherever the model
  does not answer, the provisional label stands.
- **Outbound images are rescaled once, in the core** (§8.1). Every
  `PromptBlock::Image` the UI hands in is downscaled to a 1600 px long edge
  before it reaches the wire, the echoed row, or the transcript — one
  `imgrescale::rescale()` hook at `send_prompt` entry covers all three, so a
  send, its echo and every later replay carry the same (small) pixels. JPEG
  re-encodes at q80; PNG stays PNG (and anything with meaningful alpha
  stays PNG with it), so screenshots keep their format. WebP/HEIC or a
  corrupt/unreadable payload passes through **unchanged** with an
  `Alert("sent N image(s) in their original size…")` — compression must
  never become "the message did not send". `set_image_rescale(bool)` /
  `image_rescale()` are a UI preference (default **ON**), persisted
  client-side; the core only applies it.
- **A file is UPLOADED, never inlined** (§3.4). goose's prompt converter drops a
  `resource` block whose contents are a base64 `blob` — no placeholder, no error
  — so a client that puts the bytes in the prompt shows a chip and delivers
  nothing. `send_prompt_with_files(prompt, files, expect)` therefore uploads
  each file first, chunked (8 MiB raw per chunk, ~10.7 MiB base64, which clears
  every transport hop including the 16 MiB HTTP-POST cap), through the
  `attachments` extension on the same hidden `auto`-mode session the My Day
  calls use, and only then sends the prompt with one `PromptBlock::Link`
  (`{type:"resource_link"}`) per file. The server resolves a `file://` URI
  itself: a text file is inlined as its contents (no bytes on the wire), a
  binary becomes an opaque path stub the agent acts on with its own tools.
  **A failed upload sends nothing** and raises `Alert` — a prompt that silently
  lost its attachments is the exact failure this path removes. App-side, a file
  is a `FileSource` (name/mime/size + `read(offset, len)`), so the bytes are
  pulled one chunk at a time and never held whole on either side of the
  boundary. Images keep the inline path unchanged.
- **A file the SERVER shares travels the other way as a REFERENCE, never bytes.**
  When a tool call is `grouse-tools__attachment_share` — recognised from
  `_meta.goose.toolCall.toolName` + its arguments, not from the model's prose —
  the core emits an `ItemKind::File` row carrying `files[0] = {name, mime, bytes,
  path, sha256}` and fetches nothing. `fetch_file(...)` then pulls the bytes on
  demand (`grouse-tools__attachment_read`, 512 KiB chunks, hidden `auto`-mode
  session per endpoint) and reports on `on_file`; the local copy is
  content-addressed under `<cache>/files/`. **Why it is not in the transcript:**
  measured 2026-11-03 against the live server, a tool result carrying a blob is
  stored verbatim in `sessions.db`, re-sent on every `session/load` replay, and
  shown to the model — a 1 MiB PDF is ~350k tokens of context per turn. The
  reference costs ~200 bytes and the bytes are pulled once per device.
  (goose also DROPS `resource_link` blocks inside tool results, and with Code
  Mode on — `code_execution` — a tool result never reaches the client at all:
  the only visible call is `execute javascript` with empty content.)

- **An IMAGE among those references paints as the picture, not as a chip.** The
  wire is unchanged — same `ItemKind::File` row, same on-demand fetch — but both
  clients treat a raster image (PNG/JPEG/GIF/WebP/BMP/HEIC/AVIF, up to 8 MiB,
  `bytes` absent meaning "unknown, not empty") as the reply's own content: they
  fetch it as the row appears and paint it inline, and the Android client keeps
  the private cached copy rather than exporting it to Downloads, because a
  `content://` URI is not decodable by `BitmapFactory`. SVG is deliberately out:
  neither toolkit has a loader for it, so it would paint an empty frame — which
  reads as a bug, not as a file. The predicate is duplicated by necessity
  (`Files.kt` `isInlineImage`, `ChatPage.qml` `inlineImage`); they must agree
  (docs/PARITY.md `ui.fileInlineImage`).

- **A file's NAME is display data; only its PATH is sanitised.** The
  `attachments` server writes `<sha16>-<sanitised name>` on disk (it must: the
  name is client-supplied and a name is not an address) but reports the name the
  picker gave, verbatim, as `name` — and that is what `Item.files` keeps, what the
  link block shows and what a bubble captions. Reporting the sanitised form is
  how `Q3 report (final).pdf` became `Q3-report-final-.pdf` in every client. A
  replayed row recovers the name from goose's link stub
  (`attachments::split_links`), with no size: the stub carries none.

- **A replayed thought never becomes a row of its own.** goose re-sends the
  reasoning trail on every `session/load`, but such a row would double the trail
  and carries no stable id to reconcile by. The core holds it as the thinking of
  the call that follows it (`replay_thought`), so a run's `summary`/`thought`
  rebuild identically from a replay — the label is derived from the replayed rows,
  never persisted against a `tool_call_id`.
- **There is one store per session, not one per transport.** `SessionHub` owns
  exactly one `TranscriptStore` per display session id — the main connection's
  sessions and every roam peer's alike. A `SessionGate` per store forwards
  `on_item` / `on_usage` / `on_speak` only while that key is the displayed one,
  and always forwards turn control (`on_run_ended`, `on_session_open_failed`,
  touched/status events). A background session therefore keeps accumulating (and
  is cached) without painting, and its content sets the drawer's green dot
  (`SessionHub::mark_new` → `on_session_touched`). A peer session (`roam:<label>:<raw>`)
  gets the same rich items, the same window and the same `load_older` —
  `Core::load_older` walks the displayed store, whichever transport produced it.
  The transport differs only in dial/framing, reconnect budget, browse-mode
  session list and id namespace (`session::display_id` / `ChatEndpoint::wire_id`);
  routing and painting are the core's, keyed by display id.

### 3.6 My Day (assistant-state items)

The clients' "My Day" tab is assistant-state's own working state — open loops,
waiting-ons, obligations — read over a **deterministic `_goose/unstable/tools/call`**,
not a prompt. One call is a few milliseconds of SQLite on the server; a model
turn would be a 60k-token prefill to answer "what is open", which is the whole
reason this path exists.

- **`on_tasks`** carries
  `{"open": [...], "done": [...], "tasks": [...], "errors": {...}}`. All three
  sections are fetched together (`state_items` with `state=open,snoozed`, with
  `state=done,expired`, and `task_list` with `state=running,review`) and emitted
  in ONE callback, so a UI can never paint a half-updated set. `errors` maps a
  section name to why it failed and is omitted when all succeeded — "nothing to
  do" and "could not ask" must not look alike.
- **`tasks` is handed-over work, not items.** An item is a fact that needs
  attention (re-observed, merged, evidenced, deduped); a task is an act —
  something was asked for, something did it, and a RESULT came back. Fields: id,
  title, state (`running` | `review`; the terminal states are not listed here),
  thread, `session_id`, `request` (trimmed to 300 chars), `result`, artifacts
  (`[{path, …}]`, paths in the agent's own workspace), `created_at`,
  `updated_at`. `review` means the work stopped and is waiting for a human, which
  is the only task state a tab has to make loud. A server older than
  assistant-state v4 has no `task_list`, and that shows up as `errors.tasks`
  rather than as an empty section that reads like "nothing was handed over".
- **Every row carries its own timeline anchors.** `first_seen` (when the
  assistant added it), `last_evidence` (the freshest sighting — a re-raised loop
  is an old row with new news attached, so `first_seen` alone would date it
  wrongly) and `closed_at` (when it left the board; null while open). Tasks carry
  `created_at` / `updated_at` from the same family. These were always on the wire
  (`state_items` answers `SELECT *`) and were simply dropped in projection, which
  is why no row on screen had a date. Both clients print the stamp on the row
  ("added 17:36" / "added yesterday" / "added Oct 24") and **order the in-play
  list by it, newest first** — with a date on every row the sequence has to be
  the sort order, or the page reads as dates scattered at random. The server's
  own order is by salience, which answers "what matters most" rather than "what
  happened when"; the clients keep the stamp visible so that reading is not lost.
- **Rows are slimmed by the core** (`tasks.rs`, `KEPT_FIELDS`): id, kind, state,
  title, detail, owner, `due_at`, salience, confidence, resolution,
  `snooze_until`, `first_seen`, `last_evidence`, `closed_at`, and `thread` — the
  area's **label** as one string
  (`chami-billing`), dropped when blank. assistant-state's rows
  also carry evidence, provenance and dedupe keys; those stay on the server — they
  are audit trail, not row content, and shipping them made one refresh 82 KB.
  The label is normalised in the core because the server's own shape changed under
  the client: assistant-state schema v3 (2026-10-29) replaced the `thread` table
  with a nullable label on the item, so `thread` answers as a string where it used
  to answer `{slug, title}`. `normalise_thread` accepts both and always emits the
  string, so an app built against this contract has one field to render and an
  older server cannot blank it. A thread is a grouping hint, not a container: one
  label may hold many items over its life, and nothing keys on it.
- **`open` holds snoozed rows too, so `snooze_until` is what separates them.** A
  snoozed item is still open server-side, only quiet until its wake time, which is
  why the open query is `state=open,snoozed`. A client MUST group rather than
  render them alike: put rows whose `snooze_until` is still in the future under
  their own heading with the wake time, or a Snooze tap looks like a no-op (it did).
  A snoozed row whose `until` has passed reads as open again — the server's wake
  pass (`rank`/`maintain`) flips it, and until that runs the only truth is the
  timestamp. Waking early is `state_snooze` with an already-past instant, not a
  separate tool.
- **The calls run on a dedicated HIDDEN session in `auto` mode.** goose refuses
  an app tool call in every mode but `auto`
  (`crates/goose/src/acp/server/tools.rs`: *app tool calls require auto mode*).
  Flipping the chat thread to `auto` would disarm its approvals, and patching the
  fork to allow app calls under `smart_approve` would be a security bypass — so
  the core mints one `_meta.hidden: true` session (never listed, never prompted,
  its context stays empty) and sets it to `auto`. It is created on first use and
  **dropped on any failed call**, which is what recovers from a server restart or
  from goose evicting it.
- **The params are a contract, not free-form:** canonical calls carry
  `extensionName: "grouse-tools"` and `name: "grouse-tools__state_items"` together.
  Only an explicit unknown-tool answer permits one retry with the complete legacy
  `Assistant State` / `assistantstate__*` pair, cached per endpoint and tool group.
  See `docs/GROUSE_TOOLS_CONTRACT.md` §3–4.
- **Freshness is pull-shaped, by design.** Task state changes inside goose's own
  scheduled sessions (the briefings), which `session/update` — session-scoped —
  cannot report. So there is no push: clients refresh on tab open, on an explicit
  refresh, and after every action (the core re-reads and re-emits; a UI never
  patches its own list).
- **The board is CACHED, and a cached paint is marked.** A refresh is four tool
  calls plus a thread-map read, so opening the tab used to be a spinner until all
  of them answered — and with no wire it never filled at all. The core writes the
  last COMPLETE envelope to `<cache>/my-day.json` and `tasks_paint()` replays it
  with `"cached": true` (an additive key, ignored by clients that do not look for
  it). Rules: only an envelope whose three sections all came back is written (a
  partial one would replay "nothing is open" as if the server had said it; a
  `threads` failure is not a section and does not block it), and a client that
  sees `cached: true` paints the rows but does NOT end its "refreshing" state —
  the live envelope is what ends it. The paint is a getter-shaped intent (disk +
  one callback, no network) precisely so an offline or cold-start open can use it.
- **A thread's own conversation is found by a map that lives on the SERVER.**
  `on_tasks` carries `"threads": {label: sessionId}` — assistant-state schema v6's
  `thread_sessions`, read with `thread_sessions` and written with `thread_link`.
  This is the ONLY way to find one: `session/list` pages at 50 rows (the core follows
  `nextCursor` to the end, `Core::list_sessions`), excludes 0-message
  sessions, and the assistant project is filtered out of every chat list here, so
  an idle thread conversation is unfindable by name. It lives on the server
  because a per-client copy FORKED the conversation — measured 2026-11-01,
  "Thread: Global entry" existed twice (82 and 99 messages, 21 minutes apart), one
  per device. Clients therefore mirror the map and open through `open_thread`;
  nothing in a client writes it. A label the mirror already carries is opened
  DIRECTLY by the client (`session/open` on that id) — `open_thread` is for the
  mint case, and answers `on_thread_ready`, which the client opens the same way.
  `current_thread_label` is therefore map-only: a remembered "label we last asked
  for" leaked onto every later chat, roam ones included.
- **The core MINTS the conversations, eagerly.** A refresh derives the label set
  from the rows it just fetched, then creates any that have none:
  `session/new` filed under the assistant project (`new_session_detached` — it must
  NOT bind, or a background create would move the reader out of their chat),
  renamed `Thread: <Label>`, and recorded with `thread_link`. Bounded to four per
  refresh so a first run cannot turn one refresh into sixty round trips; the rest
  converge on the following ones. The lists are emitted BEFORE that work and again
  after it, so opening the tab never waits on session creation. A failed link is
  retried on the next refresh; a failed MAP read keeps the previous map and
  reports `errors.threads` rather than looking like "no thread has a chat"
  (which is what would mint duplicates). A thread whose session will not open is
  dropped from the map at the open FAILURE — the one place a cached id is proven
  stale (grouse#19).
- **A thread gets its own conversation, filed under the assistant project.**
  "Discuss this thread" opens a real session created with the proven
  `_meta.tags["grouse.project"] = assistant_project()` association and the
  Grouse-owned persona instructions. The slug is
  exported (`assistant_project()`, C ABI `grouse_assistant_project`) rather than
  written down in a client, because the filing and the hiding below are one rule:
  **session lists drop every session in that project** (`in_assistant_project`,
  applied in `parse_sessions`, `summary_from_info` and `sources/list`), so both
  clients inherit it and no sidebar paints an empty group. The way in is the task
  surface, keyed by the row's `thread` label; a client-side map from label to
  session id is a cache, so a mapping whose session is gone must be dropped when
  the open FAILS (`on_session_open_failed`, grouse#19) — never by testing it
  against the session list, which no longer contains it.

### 3.7 The chat's work lanes (`activity()`)

What the chat is DOING, next to what it may use. goose keeps sub-agent sessions out of
ACP (`ACP_VISIBLE_SESSION_TYPES` excludes them), so the only record of a delegate's
child work is the `subagent:<id>` notifications it forwards onto the parent's delegate
row — which the core already parses into `SubagentStep`s. `activity()` exposes them:

- **A lane is BACKGROUND work: a tool call that reported a sub-agent step, or one whose
  goose tool NAME is a spawn (`delegate`, from `_meta.goose.toolCall.toolName`).**
  Nothing else, however long it runs: a `shell` command, a read, an edit are steps of
  the turn itself, they already have a live chip in the transcript, and listing them
  made a working chat read as a stack of "background commands" (reported 2026-11-12).
  The display title is the MODEL's prose ("checking the ssh banner and reverse dns"),
  so the tool NAME is the only honest identity — which is why the core records it per
  call (`TranscriptStore::tool_name`). A delegate that has not called a tool yet is
  therefore a lane with `subagent: false`: nothing has come back to say otherwise.
- **Fields:** `id` (the tool call), `title` (the run summary, else the call title),
  `detail` (the call's arguments, flattened to one line and capped — for a delegate this is
  the brief from `instructions`/`task`/`description` etc. at CALL time, not the result that
  arrives after the child finishes), `status`
  (`in_progress` | `completed` | `failed` | `cancelled` — the TOOL CALL's lifecycle),
  `running`, `outcome` (`running` | `completed` | `failed` | `cancelled` | `unfinished`
  — what a client PRINTS), `subagent`, and `steps` — the child tool calls the sub-agent
  made, oldest first (`SubagentStep`: `name`, `detail`).
- **Read `outcome`, never `status`, to label a lane.** A delegate's tool call returns
  its ack ("Delegated to subagent X") a second after it is issued and then the turn
  blocks until the child reports — so `status` is `completed` for the entire time the
  sub-agent works, and a viewer that printed it said "done" the instant three agents
  were fired (reported 2026-11-13, with a screenshot of three rows reading `output:
  Delegated to subagent …`).
- **`running` is NOT `status == "in_progress"`.** For an ordinary call it is that AND
  the chat still holds a turn (a call whose response never came keeps `in_progress` in
  the stored history forever — one real session had 27 of them, which is how a header
  badge came to claim "26 running" on an idle chat). For BACKGROUND work `in_progress`
  is not even reachable, so `running` is the TURN alone: live turn + fired after the
  newest prompt = the sub-agent is still working. goose runs a child inside its
  parent's turn, so the turn is the honest clock.
- **`cancelled` is the turn's fact, not the call's.** Stopping a turn kills the
  subagents it delegated (they share its cancel token — measured: three delegates died
  in the same second as the cancel). The store rewrites those rows' `status` to
  `cancelled` when the turn ends with a cancellation stop reason, so the label survives
  a reopen and a cache paint. A turn that ends on its own leaves them `completed`: the
  two must be distinguishable or the label means nothing.
- **It is a GETTER, not an event stream.** A client asks when its panel is visible and
  again when a tool row arrives on `on_item` (the only carrier of step/status changes),
  and on `on_run_ended`. Deriving it instead of storing it is what makes it work with no
  extra state: it reads the session's whole transcript, not the painted window, so a
  delegate that started forty rows ago is still listed.
- **Both kinds have to appear:** a sub-agent run is the thing a user cannot otherwise
  see, and a delegate still in flight is the same work before its first child call.
  One list, two badges — both BACKGROUND. A long ordinary tool run is not a third kind:
  the transcript's own chip is where it pulses.
- Clients render it as a panel over the chat (desktop: a docked pane with Tools and
  Activity tabs; Android: a sheet behind a header badge whose count is the LIVE lanes,
  so it returns to nothing when the work ends or is cancelled — the sheet is still
  reachable from the composer's "+" sheet, so a finished run is never lost). Both list
  live lanes first, then a "Finished" divider and slightly dimmed history, and NEWEST FIRST
  inside each group — the live lane used to be at the bottom of the whole history. The active
  count on the header/section mark is the LIVE-lane count only. Both show the child's last
  step as "now · <tool> · <detail>", which is real progress — the sub-agent's own calls
  arrive on this row as it makes them.

### 3.8 An area's timeline (`thread_timeline(label)`)

A thread chat opened from My Day is a CASE, not just a conversation: it starts from the
card that opened it, the conversation follows, and later cards and the actions taken on
them land in between. The client renders one vertical list and needs no second call to
render any row.

- **Sources, one clock.** The chat rows are the core's own transcript (`User`/`Agent`
  text only — a tool chip is the chat's own business, a thought is scaffolding), stamped
  with `Item.created` (= goose's `_meta.goose.created`). The cards and actions come from
  assistant-state's `thread_timeline` tool, which answers items as cards and `pulse` rows
  as actions, each with its own instant. Both arrive as epoch seconds once parsed.
- **The merge is in the CORE** (`tasks::merge_timeline`), not in the clients: two
  renderers that each merged would disagree about ties and about unstamped rows, and that
  disagreement reads as a bug. Order: the instant, with `0` (unknown) LAST rather than at
  1970; then cards before actions before attention before chat, because the world changed
  first and the conversation is the reaction; then the id, so two writes in one second
  still have one order.
- **`TimelineRow.kind`** is `item` (a card) | `action` (something done to one, with the
  pulse's own kind in `state`) | `attention` (something a scheduled run actually said) |
  `chat` (with `role` `user`/`agent`). A card's `state`, `item_kind` and `due_at` ride
  along so the UI never has to look them up.
- **Delivery is an event** (`on_thread_timeline(label, rows)`), async: the cards come from
  the hidden `auto`-mode session My Day already uses. A failure is silent — an unreadable
  board must not take the conversation down with it.
- **Not yet governed by the surface ratchet:** `TimelineRow` is deliberately absent from
  `surface.rs` until a client renders it, so its fields are not in the parity ledger yet.
  Add the record there in the same commit as the first screen, or the ledger will pin a
  shape nobody draws.

### 3.9 How much the assistant surfaces (`sensitivity(level)`)

My Day's board is the assistant's opinion about what deserves attention. This is the one
knob over that opinion: **five levels** — `calm`, `quieter`, `normal`, `keener`, `eager` —
stored server-side (`assistant-state`'s `setting` table, schema 7) and applied to the
surfacing policy as a *profile*, not a score threshold. Each level moves four constants
together (urgent cooldown, nudge-after, the long-silence window, and the "still hot" bar)
plus the per-run budget, because "tell me about slightly more things" is one judgement. The
hard daily cap is not a level: it is a stop-loss, and a test pins that it never moves.

- **`sensitivity(level)`** is the intent: `""` reads, a level sets. The set lands BEFORE the
  preview is fetched, so the numbers on screen always belong to the level on screen.
- **`on_sensitivity(data)`** answers with the server's own JSON — the current level and,
  per level, `would_recommend_now`, `held`, `cooling_down`, `next_in_hours`, and the
  observed `per_day_surfaced` and `overridden` count. A string, not a record: it is a
  SETTING's answer, not transcript state, and a new number must not move the ABI.
- **`cooling_down` exists because the first readout lied by omission.** Ranking today's
  board at five levels returned "1, 1, 1, 2, 2" — nearly identical — because the levels
  mostly move *cooldowns over hours*, not today's ordering. A knob whose readout cannot
  show its own effect is a knob nobody turns (measured 2026-11-13).
- **`overridden` is the hint about which way to drag:** it counts the runs where the model
  spoke past the recommendation. 33 in a week is evidence the level is set wrong, and it is
  worth more than any single ranking.

---

## 4. Session lifecycle (owned by the core)

- `ready` ⇔ an open session id exists. `send_prompt`/`set_config_option`/tool
  queries queue until `ready`, then flush in order. `connected` is the
  transport question and does not imply `ready`: `connect_attach` binds no
  session, so its wire is `connected` from the first `Ready`.
- Resume (`open_session`) resolves the session's real cwd: per-session cache →
  `_goose/unstable/session/info` probe (unstable) → the cwd carried in
  `session/list`. Never guess — this is a protocol footgun.
- Reconnect: exponential backoff (500ms·2^n, cap 15s, 6 attempts) on unexpected
  drop, reset on `Ready`; no reconnect on explicit `disconnect()`. Owned here,
  surfaced only via `on_status`.
- Deliberate wire replacement emits no terminal `Error`: `new_session`/
  `open_session`/`disconnect()` shut the previous connection down, and a
  deliberately closed wire reports nothing — the replacement handshake owns the
  status story (`Connecting` → `Ready`), or `disconnect()`'s own `Disconnected`
  does. Only an UNEXPECTED end surfaces `Error(String)`.
- Keepalive: the WebSocket transport pings an idle connection (ping after 30s
  of silence, checked every 5s; no reply within 15s ⇒ the connection is
  declared dropped and the reconnect above fires). Traffic suppresses pings
  entirely — any inbound byte rebases the idle timer, so a streaming turn
  never pays for one. This is what turns a silently reaped NAT/proxy path into
  a visible reconnect instead of a hung socket; UIs must not add their own
  ping/idle probes.
- One session pipeline for every transport (`core/grouse-core/src/session.rs`):
  the same ACP parameter builders, wire→item translators, `PaintPlan` cache
  policy, `SessionHub` store/display gate, and `session/update` `dispatch`.
  `spine::Conn` (WebSocket) and `roam::RoamPeer` (iroh) own only transport
  concerns — dial/framing, reconnect budget, browse-mode session list, and id
  namespace — and both implement `ChatEndpoint`, the single transmit surface.
  A protocol change lands in `session.rs` once, never once per transport.
- One prompt path: `send_prompt` resolves the owner of the displayed id, queues
  per session when the owner is not ready or a turn is running, echoes the
  prompt once, and `on_turn_ended` finalizes (run end, cache save, stamp
  re-baseline, queue flush).
- Remote-change resync: `session_info_update` debounced → probe on the session's
  owner → in-place `session/load` replay, re-probed a few times at 8s for a
  still-streaming turn. Runs for peer sessions too. This replaces BOTH the
  desktop's `sessionTouched` resync and Android's `turnResyncTick` — one
  implementation, no drift.
- Transcript accumulation: chunks append into a bubble keyed by (role,
  `message_id`); live shell output appends, the completion update replaces;
  replay chunks are gated by message id. Every text row also carries
  `Item.created` — epoch seconds from `_meta.goose.created`, which goose stamps on
  every chunk and the core read and threw away until 2026-11-13. `seq` orders rows
  inside one chat; `created` is the only clock that can place a chat row next to
  something that never came through the transcript (an area timeline's My Day cards
  and the actions taken on them). `0` means the server sent no stamp — a tool row, or
  a prompt this client echoed and never got back — and must render as unknown, not as
  1970. Caches (per-session transcript + tool
  catalog) are the core's, keyed by display id, with the freshness check
  (`messages:<count>` from `_meta.messageCount` == the cache's stamp — never
  `updatedAt`, which `session/info` moves on every load); a peer session's cache key is
  `roam:<label>:<raw>`, and `Core::save_cache_for` writes an empty stamp for an
  incomplete store on every transport.

---

## 5. Unstable interface (`grouse-unstable`)

Separate `GrouseUnstable` interface, clearly marked for retirement. Methods
(the fork shim, from the inventory):

- `steer(text, expected_run_id)` — inject into the running turn
- `export_session(session_id)` → `on_export(data)` event
- `session_info(session_id)` → probe (used by resync + cwd resolution)
- `context_report(session_id)` → `on_context_report(session_id, report)` — what fills the
  chat's context window if it were prompted NOW (`_goose/unstable/context/report`, goose ≥1.58),
  as raw JSON: `{model{provider,modelName,contextLimit}, totalTokens, segments[{category,label,
  source,tokenCount,contentPreview,parts[]}], providerManagesContext, autoCompactionPending}`.
  The SERVER attributes the next request and makes no model call, so this is a different number
  from the donut's provider-billed last request (they are ~7k apart on a 165k conversation —
  label it an estimate). Categories: `system_prompt`, `extension_instructions`,
  `additional_instructions`, `turn_context`, `tool_definitions`, `compaction_summary`,
  `messages`. Quiet on failure BY DESIGN: a server older than 1.58 answers "method not found",
  which is a missing capability rather than a fault, and no event is emitted.
- `session_project(session_id, project_id?)` — move between projects
- `list_tools(session_id)`, `session_extensions_list/add/remove(session_id, …)` — `remove` takes the extension's KEY (session list `extensionKey` = global list `configKey`), not the display name: goose renamed the wire param and rejects `name` now. UIs must match rows by key, since `extension.name` can differ from the key ("Extension Manager" vs `extensionmanager`)
- `extension_catalog(session_id)` → `on_extension_catalog(session_id, extensions)` — the third list of the extension family, and the one an in-chat tools sheet needs for rows it does NOT have. It is `config/extensions/list` asked **on the chat's own connection**, so a roam chat gets its PEER's catalog; `list_global_extensions()` below always asks the MAIN connection (the settings screen's defaults, and nothing at all on a client that only talks to peers). A sheet built from `session_extensions_list` alone can only ever show what the chat already has, which is why a chat whose lease predated an extension could not be told the extension existed, let alone add it.
- `list_global_extensions()`, `set_extension_enabled(config_key, enabled)`, `add_extension(…)` — `set_extension_enabled` takes the global list's `configKey` (goose renamed the wire param from `name` and rejects it now). `install_grouse_tools_stdio()` (ABI 35) adds the same-release `grouse-tools` extension on the connected server with `/usr/bin/env uvx` and a tag-pinned monorepo subdirectory, then re-lists
- `sources_list/create/delete/update` (projects + skills) — `sourcesCreate(type, name, description, content)` creates a GLOBAL source; project-scoped skills were removed (goose is migrating sources CRUD out of the server — grouse#5)
- `config_read(key)`, `config_upsert(key, value)`, `supported_models(provider)`
- ACP-only global config surface: `config_read_all()` emits `on_config_value(key, value)` for
  every NON-SECRET config.yaml entry goose returns via `_goose/unstable/config/read-all`,
  sorted by key (no client-side file/env access and no invented values). `config_read_ex(key,
  is_secret)` and `config_upsert_ex(key, value, is_secret)` add goose's `isSecret` field; a
  an explicit read is emitted as `on_config_value("secret:<key>", masked_value)` or
  `on_config_value("config:<key>", value)` so an ordinary key and a secret of the same name
  cannot be conflated (the callback has no `isSecret` argument). Bare keys from `read-all`
  and legacy `config_read` remain ordinary.
  `config_remove(key, is_secret)` calls `_goose/unstable/config/remove`; the caller re-reads to
  confirm. Secrets are NOT enumerable through goose's ACP surface — a client can only name one
  it already knows. Changes made here apply to new sessions; process env still overrides config.
  `config_read_for(peer, key, is_secret)`, `config_upsert_for(peer, key, value, is_secret)` and
  `config_remove_for(peer, key, is_secret)` are the same three calls addressed to ONE endpoint:
  `peer == ""` is the main wire, a label is that roam peer. An unknown/offline label answers
  `on_error("peer:<label>", …)` and writes nothing — it must never fall back to Main, which
  would put the value on the wrong server (the per-endpoint advisor model, grouse#49). The
  read uses the same `on_config_value` event; callers ask for one endpoint at a time.
- `resources_read(session_id, uri, extension)` → app html
- `recipes_list/schedule/save/delete`, `schedules_list/pause/unpause/run_now/delete/update`
- `working_dir_update(session_id, dir)`; `tools_call(session_id, name, args)` is
  **deprecated** — goose's `ToolsCallRequest` requires `extensionName`, so it now
  answers `on_tool_result` with an error instead of sending a request the server
  silently rejects; **new 2026-11-22**:
  `tools_call_named(session_id, extension_name, name, args)` sends that required
  `extensionName` (e.g. `shell` for `shell__run`), propagates the reply's
  `isError`, and answers malformed args / a blank extension name on
  `on_tool_result` so a client's reply FIFO cannot wedge. It routes by session id
  (roam ids to the owning peer, as the rest of the shim does)
- `project_memory_read/update` and `project_instructions_read/update` — project-ID-scoped
  deterministic calls. They use a per-endpoint hidden `auto` session, never the visible chat;
  failed calls evict that host and back off before minting another Goose agent. The combined
  `set_project_gates(features, grouse_tools, projects)` keeps all three client switches in force.
  Instruction injection uses keyed `append`; reusing `grouse.project-instructions` replaces the
  prior value and empty text removes it. The extra contains `# Grouse project chat: <name>`, the
  project ID, the instruction text when enabled, and a pointer to read project memories with
  `grouse-tools__project_memory_read` using that project ID (usually key `notes`). The pointer is
  applied even when instruction injection is off; instruction text remains gated by that setting.
  The display name
  comes from `sources/list`, with the ID as a fallback. Project memory itself is not auto-loaded;
  the pointer tells the model where to find it on demand. Goose rebuilds the prompt at the next
  reply, so no session reload is needed.

Server→client requests (both stable and unstable), answered by the CORE, with
the UI prompted only where a human decision is needed:

- `session/request_permission` → `on_permission_request(PermissionRequest)` → UI answers
  `respond_permission(tool_call_id, outcome)` where `outcome = Selected(option_id) | Cancelled`.
  The request carries `session_id` (display id) and `owner: String` (`"main"`
  or the peer's bare label), so an approval from a roam peer can be named on
  the prompt instead of guessed from the current screen. Responding still
  routes by `tool_call_id`.
- `_goose/unstable/session/recipe/request-params` → core auto-answers with
  defaults; if the UI opts into forms,
  `on_recipe_params(owner, request_id, parameters)` +
  `respond_recipe_params(request_id, action, values)`.
- `elicitation/create` (form mode) →
  `on_elicitation(owner, request_id, schema, session_id)` +
  `respond_elicitation(request_id, action, content)`. `session_id` is the
  display chat id the request's ACP session scope names
  (`roam:<label>:<id>` for a peer, the bare id on main; empty when the
  server did not scope it), so a client can route the form to its owning
  chat instead of surfacing it over whichever chat is on screen.

**Request ids are reply keys, not decoration (ABI 20).** Both families are
keyed by server request id and by owner: the core parks one responder per
`(family, id)`, supersedes an unanswered request with the same key, and drops a
reply whose key does not match. A client that answers "the latest form" with
the old three-argument signature strands the first server request. On the C
ABI the owner crosses as a `SessionOwner` JSON record and the new callbacks are
`on_recipe_params_request` / `on_elicitation_request`, appended to the listener
table (§3.2).

Custom notifications (gated on `customNotifications`) — each starts with a
session gate: a notification carrying a `sessionId` that is not the displayed
chat is dropped (goose's own scheduled runs status/compact constantly; without
the gate they painted "compacting" and other sessions' numbers onto the idle
client): `status_message` → `on_compaction_status`; `usage_update` →
`on_usage(used, size, cost)`; `message_usage` → `on_message_usage`.
`usage_update` is the context-window opposite number of the standard ACP
`UsageUpdate`, and — because roam only transports custom notifications — the
thing that keeps a roam session's context bar live at all.

> **Raw-JSON listeners (deliberate, documented here).** The unstable shim's
> list families deliver their payloads to the UI **verbatim as JSON strings**
> on `GrouseUnstableListener`: `on_recipes`, `on_projects`, `on_skills`,
> `on_tools`, `on_extensions`, `on_session_extensions`, `on_extension_catalog`,
> `on_supported_models`,
> `on_providers` and its per-endpoint twin `on_peer_providers` (the answer to
> `providers_list_for`; a separate callback so one endpoint's catalog never
> repaints the shared pickers), `on_config_value`, `on_export`, `on_session_probe`,
> `on_app_resource`, `on_tool_result`, and the dictation pair
> `on_dictation_config` / `on_transcript` (+ the error/compaction/message
> families). The fork wire shapes are intentionally NOT mirrored into typed
> uniffi records here — the shim is slated for retirement (GDK absorbs each
> feature), so the UI parses these JSON payloads directly and the shim is
> dropped without touching the stable contract. This is the documented
> exception to the "typed event per family" rule in §1.
> One shim-side enrichment matters: `on_providers` entries carry
> `hasCredentials` (whether any of the provider's own config fields is actually
> set — env vars count for secret keys), because goose's `configured` also marks
> local endpoints and detected CLIs usable with nothing configured. A picker that
> means "the user set this up" must require `configured && hasCredentials`.

### Dictation (speech-to-text)

`GrouseUnstable::dictation_config()` → `_goose/unstable/dictation/config`: the
provider status map as raw JSON on `on_dictation_config` (same list-reply
convention as the other shim families).

`GrouseUnstable::dictation_transcribe(audio, mime_type, provider)` →
`_goose/unstable/dictation/transcribe`: the decoded text on `on_transcript`.

`audio` is base64; `mime_type` ∈ `audio/wav|webm|mp4|m4a|mpeg`; `provider` ∈
`openai|groq|elevenlabs|local|model`. goose's dictation is **one-shot** — the
clip is the whole utterance and there are no partials — and the call is a
blocking round-trip (decode + provider), so a UI must call it off its UI thread.
This is the STT half of the voice loop; the TTS half is client-side and is fed
by the `on_speak` stream (§3.2, `docs/TRANSCRIPT_MODEL.md`).

---

## 5.5 Notification policy (`grouse-core::notify`)

Three namespace-level functions (no handle, no state) exported over uniffi and,
as JSON in/JSON out, over the C ABI (`grouse_push_parse`, `grouse_push_decide`,
`grouse_push_decide_run`). They are **the** implementation of "what does this
payload mean, and should it interrupt the user" — clients contribute only
transport and rendering, so a sender's payload behaves identically on the phone
and the desktop.

- `parse_push(raw: String) -> PushEnvelope` — `{kind: Turn|Briefing|Tasks,
  session_id?, text, run_id?}`. Never fails: a body that is not a JSON object
  (or does not parse) is a briefing carrying the raw text, because a sender with
  a broken envelope should still reach the user. An envelope with no text has an
  empty `text` (never shown), except a `turn`, which may omit it and then carries
  "The reply is ready." — the raw body is not a stand-in for a missing text.
  `run_id` is optional for older
  senders (goose's Stop hook has none); clients that watched the turn end pass
  it through `decide_notify_run` instead. **`session_id` is sender-supplied and
  untrusted**: it says what a push claims to be about, never where a Reply goes.
- `decide_notify(envelope, ctx) -> NotifyDecision` —
  `{show, summary, body, reply_session}`. `NotifyContext` is what the client
  knows: `app_visible` (Android: foreground; desktop: active window),
  `armed_session` (the session this device last sent to), `session_title` (where
  known — the desktop's sidebar has it, a push to a sleeping phone does not),
  `announce_any_turn` (true for a single-client desktop, false for the phone,
  which suppresses turns it did not arm), `announced_session` /
  `announced_secs_ago` — the last turn the client announced itself, so the same
  turn end arriving twice (the live connection sees it; the operator's sender
  pushes for it) is announced once — and `armed_owner` (see the rule below).
  Senders cannot disambiguate: goose's `Stop` hook payload carries no run id,
  so a bounded recency window is the available identity.

- `decide_notify_run(envelope, ctx, announced_run: Option<String>) -> NotifyDecision`
  — **new 2026-11-22**; the run-aware entry point clients should prefer. The
  live-connection and the sender's push deliver the same turn end by two paths;
  session-only dedupe silenced a genuine SECOND turn in the same chat. Pass the
  run id from `on_active_run` at the moment of announcing (either
  `PushEnvelope::run_id` or `announced_run` may be absent, in which case only a
  short same-session burst is suppressed). Same `show/summary/body` result.

**Reply targets and roam owners are normative (ABI 19).** The envelope's
`session` comes from the push sender, not from this client: a turn notification's
Reply action (and its conversation tap target, when there is one) MUST come from
`NotifyDecision.reply_session`, never from `PushEnvelope.session_id`; when it is
`null`, open the app instead of guessing a chat. The core sets `reply_session`
only for a `Turn` whose id matches a session this client armed or announced; `Briefing`,
`Tasks` and unverifiable turns return `null`. A `roam:<label>:<id>` id names a peer
as well as a chat, and the sender supplied both: such a turn is hidden unless
`NotifyContext.armed_owner` declares the bare label of the peer this client armed
(`nas`; a `roam:nas` value is also accepted), and even a matching, announce-any-turn
desktop gets no reply target unless that declaration is present. Roam labels cannot
contain `:` (§3.3), so the namespace is unambiguous. ABI **19** is these two JSON
record fields only — the symbol signatures and listener table are unchanged — but
a desktop built for 19 must refuse an older `.so` whose decisions lack
`reply_session`, and Android must regenerate uniffi bindings for `armedOwner` /
`replySession`.

Wording (`"Grouse replied"`, `"Grouse briefing"`, the empty-transcript fallback)
lives here too: the two clients used to say different things for the same event.
An announcer passes `announced_*` as unset: this is the *first* sighting, and the
dedupe exists only to silence the other path, never a genuine second turn.
Clients gate approval requests and "a session changed elsewhere" themselves — those
are client-local events, not push kinds.

---

## 6. Roam (parallel peers)

The core owns the peer registry (the desktop's `m_roamPeers`). Peers are
parallel connections in browse mode. A peer's connection is supervised: an
unexpected drop re-dials with the core's backoff curve and resumes the session
that was open (a peer that was never live gives up after the main connection's
6-try budget; one that dropped after reaching ready retries far longer — see
`RoamPeer::RECONNECT_MAX`). Intents (`open_session`, `new_session`) also queue
during the reconnect window the same way they queue on the main connection.
Surfaced as:

**A peer is a transport, not a second session implementation.** Both wires feed
the one pipeline in `core/grouse-core/src/session.rs`: the same ACP parameter
builders, the same `session/update` `dispatch(DispatchHost, ..)` (a peer passes a
`PrefixHost` so ids land in the `roam:` namespace), the same `SessionHub` store
per display id with the same display gate, the same `PaintPlan` cache policy,
and the same `ClientHandlers`/`connect_client` SDK client — so turn-end custom
notifications (`status_message`, `message_usage`) and recipe/elicitation server
requests work on a peer exactly as on the main connection. `RoamPeer` owns only
the transport: iroh dial + newline framing, its reconnect supervisor and budget,
its browse-mode `session/list`, and its id prefix (`ChatEndpoint::wire_id` strips
it, `display_id` adds it). Chat routes by display id: `Core::owner_for` picks the
peer for a `roam:<label>:<raw>` id and the main `Conn` otherwise, and
`Core::refresh_session` reloads a peer session on its peer
(`RoamPeer::open_session_with`, `force` honoured). Peer transcripts are cached
under `roam:<label>:<raw>`, saved by the core's policy
(`Core::save_cache_for`, incomplete ⇒ empty stamp), and a background peer chat
sets the drawer's green dot via `SessionHub::mark_new` instead of painting.

- intents: `roam_connect(card, label)`, `roam_disconnect(label)`,
  `roam_open_session(label, session_id)`, `roam_network_changed()`
- **Network changes (2026-12-09).** iroh detects network changes itself on
  desktop systems but cannot on Android, where only Java/Kotlin sees them. The
  phone calls `roam_network_changed()` from a default-network callback and on
  every foreground return: the core tells the shared endpoint
  (`Endpoint::network_change`) and wakes every peer asleep between re-dials,
  whose next failures then count from a fresh budget. Without it, a link that
  dropped while the app was frozen re-dialed over the paths and relay
  connection the endpoint had before the freeze, each attempt waiting out its
  30 s dial timeout. A dial already in flight when the call arrives is given
  until it is 3 s old and then abandoned and restarted: the dial is one blocking
  call that cannot be redirected, and one started just before a foreground
  return otherwise held the peer for the rest of its timeout (29 s measured).
  Uniffi only; the desktop does not need it.
- **Card pins (ABI 20).** A peer whose card fingerprint was enrolled is
  rejected on dial when its card changes. The core owns the pin store (0600,
  under the app cache); clients only manage it through
  `roam_card_pin(label) -> Option<String>`, `roam_card_pins() -> JSON map`,
  `roam_card_pin_enroll(label, fingerprint)` (after an explicit user
  confirmation of a re-shared card) and `roam_card_pin_clear(label)`. The phone
  reaches these through uniffi; the C ABI exports the same four as
  `grouse_roam_card_pin` (JSON string, empty for no pin), `grouse_roam_card_pins` (JSON
  object string), `grouse_roam_card_pin_enroll` and `grouse_roam_card_pin_clear`
  (both report failures through `out_err`). Showing or clearing a pin is a UI
  surface, not a protocol change: the dial-time check stays in the core.
- events: `on_roam_peer_status(label, status)`, `on_roam_sessions(label, Vec<SessionSummary>)`
- the peer's session id namespace uses the `roam:<peer>:<id>` prefix for
  sidebar grouping, exactly as today. The label cannot contain `:` and owner
  resolution takes the longest known label prefix, not the last colon (§3.3).
  `session_owner(id)` (§3.3) is the single answer to "which wire owns this id?",
  and `all_sessions()` is the merged snapshot for the drawer — clients no longer
  keep a separate roam model or re-split the prefix on every main refresh.
- every successful open, including `roam_open_session`, reports
  `on_session_opened(display_id)`; the failure counterpart is unchanged.
- session-bound unstable RPCs (tools list/call, session extensions, project,
  working-dir, resources, export) ROUTE to the owning peer's connection when
  the session id carries the `roam:` prefix — the peer answers its own
  sessions' tool/extension queries (the in-chat N-tools indicator works there).
- wire ids vs app ids: the `roam:` prefix is CLIENT-side only. The peer's own
  connection rewrites `sessionId` to its raw id at its single rewrite point
  (`RoamPeer::rpc` → `wire_params`); events echoed back to the app carry the
  app-facing prefixed form.
- the peer's `session/list` only returns sessions that HAVE messages (goose
  filters empty ones), so a just-created chat is invisible to a relist. The
  peer layer unions its open session into every emitted list — the drawer
  always shows the open chat; the next list (first message landed) replaces
  the synthetic row with server truth.

The roam transport stays the shared `grouse-roam-core` library (iroh), now a
dependency of `grouse-core`'s transport layer.

---

## 7. Resolved decisions (locked)

1. **One `CoreListener`** with many typed methods (one per event family) — a
   single callback interface; the C ABI mirrors it as one function-pointer table.
2. **Sync intents + callback events.** Every `Core` method is a synchronous
   fire-and-forget into the core's tokio runtime; results arrive on
   `CoreListener`. No async uniffi methods. See the blocking-intent exception
   in §1 (roam/unstable RPCs that must block on the reply).
3. **Full-vector `transcript()` getter.** The UI diffs against its last render.
4. **UI supplies `CacheDir` at `Core` construction**; the core owns the cache
   files under it.

---

## 8. Trust boundary for server-provided content

The core delivers server-provided content to the UI **verbatim**: `Message`
text (`Message.content`), tool output (`ToolCallUpdate.output`), app resources
(`appHtml`/`resources_read`), and chart specs (`ToolCall.kind == Chart(spec)`).
The core never escapes, sanitizes, or re-renders this content — it is raw text
and raw server-rendered HTML/JS as the goose server produced it.

Consequences for every UI (this is a policy, not implemented in the core):

- The server is **untrusted** at the rendering boundary. All bytes that
  originate from `content`/`output`/`appHtml`/chart specs MUST be treated as
  untrusted by the UI that renders them.
- **Plain-text renderers are safe by construction.** Rendering
  `Message.content` as plain text (no parser that interprets HTML/JS) cannot be
  injected into.
- **Any HTML/JS surface MUST sanitize or sandbox at that surface.** A WebView
  that renders `appHtml`, or a RichText/HTML renderer for `Message.content`,
  must apply a Content-Security-Policy, a sandboxed iframe, and/or HTML
  sanitization before the bytes can reach the document. Escaping in the core
  would corrupt servers that legitimately send HTML (see S-RC-8): the guard
  belongs at render time, owned by the platform UI.
- Chart specs are embedded as JavaScript string literals; a UI embedding them
  into a `<script>` element MUST JSON-escape the spec and neutralize `<` so the
  spec cannot terminate the surrounding script element.

Root policy reference: `AGENTS.md` protocol notes → "Trust boundary".
