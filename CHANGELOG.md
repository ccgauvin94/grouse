# Changelog

All notable changes to Grouse are recorded here. The format is based on
[Keep a Changelog](https://keepachangelog.com/), and this project adheres to
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.4.5] - 2026-12-31

### Fixed — memory pointer works with instruction injection off

- **Core:** new tag-only project chats receive the project-memory pointer even when instruction
  injection is disabled. Instruction text remains gated by the project-memory setting; memory
  content itself is still read on demand through grouse-tools.

## [0.4.4] - 2026-12-31

### Fixed — project prompts point to project memory

- **Core + clients:** every Grouse project prompt now includes the project ID and explicit
  `grouse-tools__project_memory_read` / `grouse-tools__project_memory_update` guidance, including
  projects with empty instruction text. Existing tagged sessions were repaired with the same
  keyed, idempotent prompt extra; memory content remains on-demand rather than auto-loaded.

## [0.4.3] - 2026-12-31

### Fixed — complete the tag-only project migration

- **Projects:** converted the remaining existing-project sessions to `grouse.project` tags and
  unfiled deleted-project rows. No legacy `project_id` values remain.
- **Core + Android + Roam:** removed legacy project read/write fallback, made project creation and
  filing require proven tags, and kept fresh tag-based grouping independent of the memory-editor
  toggle. Project catalogs now drive membership claims before session refreshes.

## [0.4.2] - 2026-12-31

### Fixed — Android project membership and filing use Grouse tags

- **Core + Android + Roam:** derive project membership from fresh `grouse.project`-filtered
  session lists instead of expecting tags in ordinary `session/list` rows. Tag-only chats no
  longer appear unfiled, and instruction fan-out performs its own fresh server-side walk.
- **grouse-tools:** project tag set/delete atomically clear Goose's legacy `project_id`; Grouse
  project association is tag-only and has no legacy fallback.

## [0.4.1] - 2026-12-31

### Added — portable ACP and Goose-owned project metadata

- **Core + clients:** completed the portable ACP endpoint, replay/cache degradation, boolean config,
  reconnect, and Roam capability-lifecycle work, with fail-closed behavior for plain ACP peers.
- **grouse-tools:** added transactional `session_tag_set` and `session_tag_delete` mutation for
  Grouse-owned tags in Goose's sessions database. Project memory and instructions now share that
  database in `project_records`, with validation, authorization, read-back verification, and
  default-off feature gates.
- **Projects:** migrated existing Goose project associations to Grouse-owned tags while preserving
  legacy `projectId` fallback where tag support cannot be proven.

### Fixed — context reports stay on the post-compaction generation (gh#184)

- **Android:** context-report requests now carry unique identities and conversation generations.
  Compaction invalidates cached and in-flight reports, late replies cannot be cached or painted,
  and the generation is checked again on the main thread. Per-session tracking covers compaction
  that finishes in the background or after a chat switch; destination cache/loading state is reset
  explicitly on a switch. Fresh tokenization is requested only when the report UI/cache was in use
  or a request was already outstanding.

### Removed

- **Composer Presets (gh#167):** the duplicate recipe-list entry points are gone from
  Android, desktop and macOS. Recipes, their existing dialogs and recipe slash commands
  remain unchanged.
- **Desktop top-bar Roam pins (gh#166):** the header pill is gone. The per-endpoint
  **Roam card…** menu, pin dialogs, changed-card recovery and core enforcement remain.

## [0.4.0] - 2026-12-26

### Added — one versioned Grouse ↔ grouse-tools contract

- **Monorepo + releases:** a `grouse-tools` snapshot now lives at `server/grouse-tools/` (original
  history remains in its repository and `archive/grouse-tools-history`).
  Root `VERSION` drives Android, desktop, macOS, the Rust handshake, the Python wheel and the
  installer. One full-semver tag builds the APK, Flatpak, wheel and HTTP container archive;
  `scripts/sync-version.py --check` and the new CI job reject drift.
- **One namespace:** client-initiated calls use `grouse-tools__*` first. Legacy pairs are a
  migration fallback only on an explicit unknown-tool answer, cached per endpoint and tool group;
  real errors and ambiguous outcomes are never retried. `grouse_tools_info` exposes the shared
  release and independent contract version/capabilities.
- **Settings + install:** Android and desktop gain a Grouse-tools gate for files, push and
  My Day/threads. Off refuses transfer and contract calls explicitly — attachments are never
  silently dropped — and unregisters push. Settings also offers a connected-server stdio install
  and copyable Streamable-HTTP instructions. The toggle is client-local; it does not globally
  disable the extension for other clients or scheduled jobs.
- **Prepared send:** the client no longer calls Nextcloud directly. It sends only the exact hash
  and confirmed To/Cc to `grouse-tools__state_prepared_send`; the server revalidates the one
  allowlisted action and recipients and executes through Goose ACP without taking a Nextcloud
  credential. A lost response means CHECK SENT, never an automatic retry.
- **Contract documentation:** `docs/GROUSE_TOOLS_CONTRACT.md` owns ownership, compatibility,
  installation and migration rules; `server/grouse-tools/docs/TOOLS.md` records the complete
  client-required inventory and argument shapes.

### Fixed — the consolidated server preserves live cards and writable mounts

- **Notifier compatibility:** the vendored snapshot had fallen behind the live server and dropped
  `notify`'s optional `card` argument and canonical `grouse-card` relay. Both are restored, with
  the push remaining plain text and regression tests for the wire form, limits and dispatch.
  Compaction verification continues to honor `GOOSE_SESSIONS_DB` rather than a host-specific path.
- **Container mounts:** the HTTP image now runs as UID 1000, which is unprivileged in the container
  but maps to the host user under the supplied Quadlet's `UserNS=keep-id:uid=1000,gid=1000`.
  The previous arbitrary UID mapped to a subuid and could not write the existing attachment or
  session directories. CI now proves a real host-mounted write as well as the HTTP smoke.

### Fixed — the advisor sees the full message before judging a turn

- **Core:** the advisor prompt clipped the user's ask at 1,200 characters and the agent's reply
  at 2,000 characters, and showed only the first 24 tool calls, with no warning that the turn
  was incomplete — so it could write a `[concern]` about a sentence or step it had never seen
  (e.g. complaining the reply ends mid-sentence when it was the input that was cut). The ask and
  the reply are now included IN FULL, tool-call coverage raised to 40, and the prompt names
  `…` clips on individual tool arguments/results so the reviewer reads the file or command
  instead of guessing.

### Added — a chat running on another device shows as running in the lists (gh#62)

- **Core + both clients:** the drawer / sidebar now asks the core about the chats it is
  showing (`Core::probe_active_runs(ids)`, C ABI `grouse_probe_active_runs`) and the core
  bounds the work — at most 5 chats per ask, one batch per 10 s, one probe per chat per
  10 s — and routes each id to its own wire (main or a roam peer). A run found goes through
  the same `session/info` → `adopt_probed_run` path an open already uses: it seeds turn
  state (Stop / Steer), starts the existing 3 s follower, and announces `on_active_run`,
  so the Android list marker and the desktop sidebar dot light up with no new client
  logic. A probe only ever ADDS a marker — a probe never settles a live turn, and an
  unprobed chat is never shown as idle.
- **Not in this change:** live mid-stream re-attach to a run another connection is
  streaming (needs server changes — upstream, gh#1) and attribution ("running on your
  desktop") — the protocol carries no device identity, so the copy stays "running".

### Fixed — Android holds its connection through a whole turn, not only after it stops being visible (gh#121)

- **Android:** the foreground service and wake lock were armed only once the app left the
  foreground (`syncService()` gated on `!appForeground`), so while a chat was *on screen*
  there was no foreground service — and swiping the app from Recents (or the OS reclaiming a
  hidden task) killed the process mid-turn, closed the ACP socket, and made goose cancel the
  run. The hold is now armed for the WHOLE duration of a turn (and for any queued prompt) and
  released at the moment the work stops, exactly as before — still no idle hold and no
  permanent notification.
- **Core + Android:** the dev-chat advisor's review (and a tool-run label pass) runs on a
  hidden session AFTER the visible turn ends, so the phone released its hold at `run_ended`
  while the review was still spending tokens on the wire — one of the ways a long/multi-step
  turn dropped when the phone slept. The core now announces hidden side-channel work as a
  per-kind count on `on_hidden_work(kind, count)` (`advisor`, `labels`; 0 when the last pass
  ends) plus a `Core::hidden_work()` getter (C ABI 33 adds the listener slot and
  `grouse_hidden_work`), and Android folds `count > 0` into `hasWorkToProtect()` with its own
  wake-lock owner; a foreground return re-asks the core so an edge missed while frozen is not
  missed forever.

### Fixed — a new desktop chat no longer stays on Stop after its first turn (gh#165)

- **Desktop:** a new chat has no session id until the core's `session/new` reply arrives
  (`newChatInMode` clears `m_currentSessionId`). `onSessionOpened` ignored that reply because
  the ids did not match, so the desktop stayed on `""`: the first send armed `m_prompting`
  with `m_promptingSessionId = ""`, and when the turn ended `onRunEnded(<real id>)` returned
  at its id check without clearing `m_prompting`. The composer then stayed on Stop /
  "Queue a message…" and every later send was parked in the queue and never sent. A new chat
  now adopts the id the core assigned (only while it has no id, is not on the landing page and
  is not a peer chat), re-points a latch armed on `""` at that id, and `onRunEnded` clears the
  latch when the ending session is the chat on screen or the owner the latch was armed with —
  a background chat's turn end still leaves this composer alone. Two `tst_manager` cases cover
  the adoption and the latch release (43/43 in the desktop suite).

### Fixed — Android can create Roam chats again (gh#164)

- **Android:** `newRoamSession` / `newRoamSessionIn` only fired the core's `roamNewSession*`
  and left the screen on the previous chat — with *its* `busy`/`turnInFlight` state — until
  the peer's `session/new` answer arrived, so tapping New chat on a chat with a live turn
  read as "a turn is in progress": the composer stayed on "Queue a message…"/Stop and the
  new chat was never entered. The roam path now resets the screen and turn routing
  synchronously (the same shape `newSession()` uses for the main wire: no current session,
  empty composer, `resetTurnRouting(null)`) before the core call; the assigned id arrives via
  `on_peer_new_session` → `openSession("roam:<label>:<id>")`.
- **Android:** a peer's `alert: <why>` status (`command_failed` on a healthy link, e.g. a
  failed `session/new`) no longer overwrites the peer's `ready` lifecycle state — every
  `roamStatus == "ready"` gate would flip false. It is surfaced as a notice, and a failed
  new-chat puts the screen back with the message instead of leaving the old chat.
- **Android:** a prompt typed while the new chat was being created (session id `null`) is
  re-keyed onto the new session in `on_peer_new_session` and sent, instead of parking in the
  queue under a key nothing ever drains.

### Fixed — the context breakdown reconciles with the donut (gh#143)

- **Finding (measured, no server change):** the two numbers measure different things by
  design, but the gap was ~10× what the feature assumed (286k billed vs 212k estimated on a
  1M window). goose's `context/report` estimate counts visible text, tool requests and tool
  results with its own tokenizer and ignores the assistant's **thinking** blocks — while a
  `preserves_thinking` provider (our `opencode_go` models) replays that thinking text with
  every request, and the provider's count includes it. Across five long chats the gap
  (provider input − estimate) tracked the replayed thinking text's size almost exactly
  (~3.3 chars/token; ~200k of a 613k request on a 24k-message chat).
- **Android & desktop:** the breakdown now shows that gap as its own row ("Replayed reasoning
  & tokenizer", `+74k`) and a reconciled provider total ("Provider-billed last request —
  286k / 1.0M"), so the itemized rows add up to the donut's number instead of contradicting
  it. The estimate header stays as before; no numbers change, the missing ones are named.

### Fixed — Android elicitation choices stack vertically (gh#137)

- **Android:** `ElicitationSheet` drew a field's `options` as `FilterChip`s in a horizontal
  scroller, so long labels (the `ask_user` tool folds each option's description into its
  title) pushed the later choices off-screen behind a sideways swipe inside a vertically
  scrolling sheet. Each option is now a full-width radio row on its own line with a wrapping
  label, so the sheet has one scroll axis and every choice is visible in order. The selected
  option's description still shows under the list.

### Fixed — Android no longer snaps to the bottom while scrolling down (gh#149)

- **Android:** the transcript's follower (`LaunchedEffect(listState)` in `ChatTranscript.kt`) read
  `follow` directly, capturing the value from when the session opened (usually `true`). The
  drag-start collector updated the screen's `follow` state, but the long-lived effect never saw
  it — so after a reader scrolled up, the next `EndFrame` emission (the live row scrolling back
  into view changes its measured size from `-1` to its height) triggered `scrollToItem(0)` and
  snapped them to the bottom. The follower now reads the live value via `rememberUpdatedState`.

### Fixed — live tool chips no longer bounce while their ellipsis animates (gh#144)

- **Android:** the running-step ellipsis (`liveDots`) appended 1–3 `.` characters to the
  chip label text, so a label near the wrap boundary flipped between one and two lines on
  every 900 ms tick and the chip (and every row below it) bounced up and down. The dots are
  now an `AnnotatedString` of fixed width — always three dot cells, the trailing ones
  transparent until the ramp reaches them — and tool-chip labels are single-line
  (`maxLines = 1`, ellipsis) so a long label truncates instead of wrapping. Same treatment
  for the `Thinking` line and the "Grouse is working…" readout (the dots occupy constant
  width there too, so a wrapped readout no longer reflows each tick).

### Fixed — roam chats order by their last message again (gh#145)

- **Core (both clients):** two things kept a peer's chat list out of last-message order.
  (1) `Core::list_sessions` — the sidebar refresh both clients call on drawer open / reconnect —
  only refreshed the main wire, so a peer's list stayed in the order of its last handshake
  and a roam chat you had just talked in never moved up. It now re-lists every peer too (before
  the main-connection guard, so a roam-only client refreshes its peers), honoured only for a
  live/connecting peer via `RoamPeer::relist`'s status gate.
  (2) A `session_info_update` from a peer overwrote the stored row's `updated_at` with the
  notification's `updatedAt` — the server's `updated_at`, which goose bumps on renames, name
  generation and every `session/load`, not on message activity — so a renamed or merely
  opened old chat jumped to the top over chats with newer messages. The row's ordering key is
  now left as the last-message time (`_meta.lastMessageAt`); the touch's own `host.touched`
  path re-lists the peer and brings the factual timestamp back with the title.
- **Desktop:** clicking the Roam sidebar tab triggers the same refresh, so the roam cards are
  re-read when the tab opens.
- **Android:** the drawer-open `refreshSidebar` already calls `listSessions`, so it picks the
  peer re-list up with no client change.

### Fixed — a roam peer reconnect no longer steals the display from the chat on screen (gh#138)

- **Core (both clients):** a roam peer's supervised reconnect resumes the session that was
  open on that peer when the link dropped — and it did so through the same `load_session` a
  tap uses, which unconditionally claims the core's global display gate (`hub.display`). If
  the reader had switched to a main chat (or another peer) in the meantime, the resumed
  session took the display over and every row the chat on screen emitted was gate-dropped:
  the echo of a sent reply, its CoT, its tool rows and the reply itself all vanished until a
  reload re-displayed the chat ("my reply immediately disappears"). The peer resume now
  follows the same conservative rule as the main wire's reconnect resume
  (`on_connection_ended`): it re-opens the owed session only while that session is the
  displayed chat; otherwise the resume is skipped (the session keeps its `open_session_id`
  and its cache, and reloads normally when tapped). `load_session` itself now keys its
  display claim on what is on screen: every user-intent open already displayed the chat
  before queueing the load, so a stale queued open (tap a roam chat while its link is down,
  then switch to another chat) loads into that chat's own background store instead of
  stealing the gate, and only an on-screen open announces `on_session_opened` or a load
  failure.

### Fixed — chart cards render again on Android and desktop (gh#134)

- **Core (both clients):** autovisualiser chart calls now go through one validating
  normaliser (`session::translate::chart_spec`). The autovisualiser takes `data` as flat
  ChartData (`{type, datasets, labels?, title?, subtitle?, xAxisLabel?, yAxisLabel?}`) — what
  the model actually sends, the core passes it on as-is (a Chart.js config or JSON-encoded
  `data` is accepted and flattened too). A call the server REJECTED no longer becomes a
  chart card: the model's malformed attempts carried a stray top-level `data` beside an
  invalid payload, and the old fallback took that as the spec and drew an empty chart; an
  invalid/missing `datasets` now leaves the row a plain tool call so the server's error text
  shows.
- **Android:** the chart WebView embedded the spec as a JSON *string* (`JSONObject.quote`)
  and then read `spec.type` / `spec.datasets` off the string — always `undefined`, so every
  chart drew an empty canvas. The template now `JSON.parse`s it, accepts both the flat and
  nested shapes, uses the title/subtitle/axis labels, and shows any failure INSIDE the card
  (the error `<pre>` used to be appended below the 224 px wrap inside a fixed 240 dp
  WebView, i.e. invisible — which is what the blank cards were).
- **Desktop:** `ChartBubble.qml` required a nested Chart.js config (`s.type && s.data`) and
  showed "Chart data unavailable" for goose's flat ChartData. `parseSpec` now normalises
  both shapes, reads the flat `title`, and rejects a dataset-less spec; scatter points
  accept `[x, y]` pairs too. `ChartPage`'s chart height accounts for the flat title.

### Added — the macOS (SwiftUI) client joins the release

- **macOS:** 0.4 is the first release that includes the SwiftUI Mac app. It carries this
  release's client features: composer slash-command suggestions (name, input hint and
  description, including the local `/advisor`), composer **Presets** (the server's saved
  recipes as one-tap starts) and the chat's **Files / artifacts shelf** (`Core.artifacts`,
  with Fetch/Open for server-shared files). Built on a Mac with `clients/macos/build.sh`;
  no CI compile or notarized release artifact yet (see `clients/macos/README.md`).

### Added — slash commands carry their description and input hint (recipe commands)

- **Core (both clients):** `on_commands` now carries a `SlashCommand` record (`name`,
  `description`, `hint`) filled from ACP's full `AvailableCommand` instead of a bare list of
  names, so goose built-ins and recipe slash commands show what they do in the composer's
  autocomplete on both clients. The C ABI slot is unchanged (JSON entries with the extra
  fields); the desktop parses the objects and Android uses the generated record.
### Changed — the dev-chat advisor reviews tool-using turns only, and `/advisor` runs it on demand

- **Core (both clients):** the automatic dev-chat advisor review now runs only when the turn
  had reviewable tool calls — a prose-only turn is skipped, and so is a turn whose only
  tools were web searches/fetches. The new Grouse-local `/advisor` slash command (merged into
  the slash-command offer while the advisor switch is on, intercepted in the core so it never
  reaches goose) reviews the last completed turn on demand, bypassing the gate.
### Added — artifacts shelf: every file and image in a chat, one list

- **Core (both clients):** new `Artifact` record and `Core::artifacts(session_id)`, derived
  from the transcript's `Item.files` and `Item.images` (deduped by digest), exposed over
  uniffi and as the C ABI symbol `grouse_artifacts` (ABI bumped to 32).
- **Desktop:** a `Files` button in the chat header opens `ArtifactsDialog.qml` — thumbnails
  for images, name/kind/size for everything, Fetch for shared files.
- **Android:** Artifacts entry in the chat actions sheet opens a dialog listing a chat's
  files and images, with Fetch for shared files (image previews are desktop-only for now).
### Added — composer presets: saved recipes as one-tap starts

- **Desktop + Android:** a `Presets` control in the composer lists the server's saved goose
  recipes (title + description) and starts one with `runRecipe` — the composer-side entry
  point for recipe-backed presets such as a Deep Research recipe (prompt, tools and model
  live in the recipe on the server).
### Fixed — a chat reopened mid-turn keeps its live stream (gh#111)

- **Core (both clients):** opening (or fully refreshing) a chat whose turn is
  still streaming used to send a bind-only `session/load`, and the load's
  fresh-cache suppression window made `accepts_chat` drop every LIVE chunk that
  arrived for that session while the load answered — the CoT, tool rows and
  reply tail went invisible until the next open. The live-turn open now binds
  locally with no wire load at all on both the main wire and a roam peer (the
  connection streaming the turn is already attached to the session), and
  re-emits the chat's own provider/model/effort from a per-session config cache
  so the picker does not keep another chat's options. A spine test drives
  send → switch chat → reopen the live chat and asserts no `session/load` is
  sent and a live chunk still lands.
- **Android:** `ConnectionManager.open()` cleared ALL turn state (the in-flight
  set, active run ids and the wake-lock owners — roam peers included) on every
  main-wire open, including a live reuse on the same connection where turns are
  still streaming and still deliver `RunEnded`. It now clears only the main
  wire's turns and only when a new wire is actually dialed; a live reuse keeps
  every turn as it was.

### Fixed — the label summarizer keeps its pin while the chat's model is unknown (gh#111)

- **Core (both clients):** with no `GROUSE_LABEL_*` override the label pin is the
  chat's own provider/model, and when the chat's model was not recorded yet the
  pin read as `(None, None)` — "server default" — which differed from the applied
  pin, so `hidden_session` dropped the cached label session and minted a fresh
  goose agent on every pass (`labels pin changed (opencode_go · deepseek-v4.1-flash
  -> server default) — minting a fresh one`, in the gh#111 turn log). "Unknown"
  now means no opinion: the cached session keeps its pin, and the pin is only
  re-applied (in place) once the chat's model is known.

### Fixed — the label summarizer follows the chat's own model

- **Core (both clients):** the run-label summarizer's hidden session was minted
  with a bare `session/new`, so with no `GROUSE_LABEL_PROVIDER` /
  `GROUSE_LABEL_MODEL` override it ran on the SERVER default provider/model — not
  the chat's selected model, which is what the docs already claimed. The chat's
  `(provider, model)` is now learned from its config options (session/new|load
  replies, `config_option_update` notifications and our own `set_config_option`
  picks) and pinned on the hidden session, re-applied in place when the chat's
  pick changes (no remint, no extra goose agent). The operator keys remain an
  explicit override.
### Fixed — desktop Tools/context panel no longer freezes the UI (gh#112)

- **Linux desktop:** opening the Tools panel or refreshing the context token count ran
  synchronous core RPCs on the Qt main thread: three catalog/tool/extension-list calls
  (`refreshToolGroups`) plus the server's context-report tokenizer call, which can take
  seconds on a long chat or Roam peer. They now run off the main thread, the context
  report runs on its own worker so a slow tokenizer pass cannot hold up chat switches,
  and the report is requested lazily (only for a visible, expanded Context section and
  only once per chat) with a pending state on the refresh control and in the breakdown.
  The other catalog/config/export calls that block on synchronous RPCs moved to the core
  worker in the same pass, and tool-group refreshes from a show/switch/expand burst are
  coalesced into one pass.
### Fixed — a sent prompt never stalls the UI on its image policy (gh#53)

- **Core (both clients) + Linux desktop:** the outbound image rescale ran synchronously
  in the caller's `send_prompt`/`send_prompt_with_files`, so a photo send could block the
  caller's UI thread before the echoed row landed. The core now applies the image policy
  on the runtime (after marking the session busy synchronously, so a double-tap parks the
  second send behind the first turn) and only for prompts with images it would process;
  the desktop now also reads/base64-encodes image files and serializes the Prompt JSON on
  the core worker instead of the UI thread. Added a double-submit/ordering spine test.
### Fixed — desktop polish (gh#113–#117)

- **Linux desktop:** the queued/steered message card gets bottom breathing room above
  the composer (gh#113); project headers give the `N chats` count more right margin
  (gh#114); project chats are indented under their project header because session rows
  now carry their section (gh#115); the model picker reserves the overlay scroll bar's
  gutter so the check mark is never covered (gh#116) and separates the Thinking effort
  row from the model list with a divider (gh#117).
### Fixed — a lost link resyncs an advisor review instead of dropping it

- **Core (both clients):** a review whose `session/prompt` reply or truncate call failed
  because the Roam/main wire dropped (e.g. the phone slept during the review) used to be
  discarded silently — `advisor …: prompt=… truncate=… — cooling off` — so notes were never
  shown even though the hidden session on the server held the finished reply. The core now
  keeps the hidden session's wire id and, when the endpoint is Ready again, exports the
  hidden session (`_goose/unstable/session/export`), reads the last assistant text,
  truncates it and delivers the notes if the chat's epoch still matches. If the reply text
  already streamed in full before the failure, it is delivered immediately instead of being
  dropped.
### Fixed — a changed advisor model reaches the next review

- **Core (both clients):** the advisor (and label) model pin was only applied when a hidden
  session was first minted, and a successful review truncates and reuses that session — the
  server keeps the model on the session, so changing the Advisor model (e.g. the per-endpoint
  row on a Roam endpoint) kept running reviews on the old model until the hidden session
  happened to be re-minted. The core now re-reads the operator's pin before every review,
  remints the hidden session when it differs, and logs the pin (`advisor model pin: …`) in
  the turn log so the applied model is checkable.
### Added — turn-log diagnostics for invisible live turns (gh#111)

- **Core + Android/Linux desktop:** the turn log now records, at send, the
  displayed session key, whether store emissions are held, the item count and
  whether the local echo ran; recent display transitions and `SessionGate` drops
  ride as `TRACE` lines; and a `STATE` line reports the displayed store's hold,
  held-op count, item count, replay/suppress flags. `turn_diag` (and both
  clients' live readouts) now include `displayed`, `held`, `held_ops`,
  `suppressing` and the UI row count, to pinpoint whether an invisible turn was
  gated, held, or lost between core and client.
### Changed — per-endpoint actions menu with roam card editing

- **Linux desktop:** each Roam endpoint row now opens one actions menu (⋮) with
  **Advisor model…**, **Roam card…** (that endpoint's pinned fingerprint and
  clear-pin confirmation), and **Remove endpoint**, instead of separate gear and
  trash buttons.
### Fixed — tok/s reflects generation speed, not the first-token wait

- **Android and Linux desktop:** the per-message stats line divided output tokens
  by the full request duration, which includes goose's `timeToFirstTokenMs`; it now
  subtracts TTFT before computing tok/s (falling back to elapsed if TTFT is absent
  or not less than elapsed).
### Changed — elicitation forms show their question and option details

- **Android and Linux desktop:** form elicitations (including goose's new `ask_user`
  tool) now display the schema's `description` as the message body, and when an option
  carries a description the picker/chips show the selected option's explanation.
  (gh#103)
### Fixed — approvals and forms surface in their own chat

- **Android and Linux desktop:** a tool-approval request or an elicitation form
  opened over whichever chat was on screen, giving no context for what was being
  approved. Now a request for the chat you are looking at opens its sheet/dialog
  as before, while a request raised elsewhere appears as a compact top banner
  naming that chat ("Approval needed in … — Review"). Review opens the owning chat
  and its prompt there; dismissing the banner leaves the request queued so opening
  the chat later still surfaces it. Recipe parameters (raised from the catalog,
  not a chat) keep their global sheet. The core now carries the owning display
  session id on every elicitation (ABI 31) so prompts can be routed.
  (gh#104)
### Fixed — Roam chats stay out of the desktop Main list

- **Linux desktop:** after dialing a Roam endpoint its chats appeared under the
  Main sidebar tab in `peer:` groups; the Main list now shows local sessions only,
  matching Android's drawer. Roam chats remain in the Roam tab (gh#108).
### Fixed — desktop side panel scroll bar, resizable sections, saved pane widths

- **Linux desktop:** the Tools/Activity scroll bars were clipped at the panel edge
  (`ScrollBar.vertical` now anchors to the list's right edge like the other lists)
  (gh#105).
- **Linux desktop:** Context, Tools and Activity can now be resized up/down by
  dragging the dividers between them; the split is remembered across restarts as
  relative weights (gh#106).
- **Linux desktop:** the left sidebar width and the transcript ↔ side-panel width
  are persisted across restarts instead of snapping back to their defaults
  (gh#107).
### Fixed — an explicit connection port survives a restart

- **Android:** saving port **3284** (or **3285**) was rewritten back to **443** on every
  cold start: two legacy port migrations in `SecureStore`'s `init` ran unconditionally,
  not once, so the next launch reset the saved value and connection attempts hit 443.
  The migrations are gone; `443` remains only the fallback for an unset port and an
  explicit value is returned verbatim. (gh#100)
### Fixed — recipe editing picks a model instead of typing one

- **Android and Linux desktop:** editing a recipe's model now offers the selected
  provider's models from goose's provider inventory instead of only a free-text field
  (Android) or the active chat provider's list (desktop). The picker's provider chips
  switch the list, picking a model pins that provider alongside it, `Server default`
  clears the model pin, and Android keeps a `Custom model…` escape hatch for ids goose
  has not listed.
### Changed — the New chat kind is a chat/dev slide toggle

- **Android and Linux desktop:** the New chat row's **Dev** label and stock Switch are
  now a two-icon slide toggle: a chat glyph on the left (the default) and the dev `</>`
  glyph on the right, with the thumb sliding between the selected side. The row still
  says which kind of chat a tap creates and still resets to plain chat afterwards.
### Fixed — a fresh desktop lists its chats, and a delegate keeps its own row

- **Linux desktop:** a fresh install's chat list was empty until some other session
  event happened: `Manager::refreshSessions()` called the synchronous
  `grouse_all_sessions` snapshot getter (and discarded the returned string) instead of
  `grouse_list_sessions`, so it never asked the server for `session/list`. It now
  triggers the wire refresh and consumes/frees the core's merged snapshot immediately;
  the session callbacks also prefer that snapshot, so a main-wire refresh cannot wipe
  peer grouped rows. (gh#95)
- **Transcript core:** a `delegate` call no longer joins a tool-run group or becomes
  the anchor the next call is grouped with — it is its own top-level `Tool` row and a
  phase boundary on both sides, so its child `SubagentStep`s stay visible; the live,
  replay and cache-rebuild shapes agree. (gh#60)

### Fixed — provider and model catalogs refresh reliably

- **Android and Linux desktop:** opening a provider/model picker now asks goose to refresh
  the saved provider inventory from the providers' live APIs
  (`_goose/unstable/providers/inventory/refresh`) before reading it, and the model picker
  also re-asks for the active provider's live model list. Previously `providers/list` was
  only read: a model or provider added on the server stayed invisible until a session or
  config change triggered goose's own refresh, and the desktop picker never even asked for
  live models. (gh#93)
- A valid **empty** inventory now clears the list while a malformed/missing reply keeps the
  previous one; a late models reply for a provider the user already left (or a failed
  fetch) no longer pins or repaints the current provider's list. Android and desktop both
  merge the live model ids the catalog does not feature.
- **C ABI 30:** adds `grouse_unstable_providers_refresh` and
  `grouse_unstable_providers_refresh_for`; the Android/AAR core library is rebuilt.

### Changed — a finished card in chat rests collapsed

- **Android and Linux desktop:** a chat card's heading collapses and expands it, and a card
  whose issues have all left the board (Done, Not real, expired) starts collapsed instead
  of staying open with a struck-through line. Tapping the heading still shows the card's
  body and the old issue. It only collapses once a complete, live board is known, so an
  empty or failed refresh never hides an open issue.

### Fixed — desktop shows the dev advisor's notes inline

- **Linux desktop:** the dev advisor's notes now render in the chat stream the way
  they do on Android — a severity gutter, the advisor icon, "Advisor" and its
  severity. Two regressions had hidden them: the row was nested inside the error
  banner (which is invisible except on errors), so an advisor row left a blank gap,
  and the C++ projection dropped the severity (`Item::detail`), so the badge could
  never label or colour itself. The projection is pinned by `tst_manager`.

### Added — macOS: the Assistant, and images in chat

- **Assistant:** the sidebar has **Assistant** (its chat) and **My Day** (with how many
  things need you) at the top. The Assistant chat shows the same one-line board as the
  phone and the desktop. My Day lists every open item, the ones that need you first,
  with Discuss (its own issue chat), Snooze, Done and Not real (one tap, optional reason
  and note), decision buttons, and drafted replies with Copy, Send… and Dismiss. **New…**
  files something in its own chat.
- **Images:** attached, dropped or pasted images (⌘V takes a screenshot or a copied
  image) are sent inline so the model sees them, shrunk to a JPEG first when they are
  over 2000 px or 3.75 MB. The composer shows a thumbnail. Other files are still
  uploaded and linked; ⌘V also attaches files copied in Finder.
- `clients/macos/test.sh` runs the new Swift tests.

### Fixed — the dev switch and the projects cache keep their promises

- **Linux desktop:** flipping the New chat row to **Dev** and then doing anything else —
  opening a chat, switching to the Roam tab — now flips it back. The sidebar is always
  visible, so there is no drawer to reopen; leaving the pane is the reset. (gh#56)
- **Android:** an empty projects reply no longer overwrites the saved project list. One
  bad reply used to survive a restart and launch with an empty drawer; the cache now
  keeps the last non-empty list while the live list still takes every reply. (gh#43)

### Changed — closing needs no typing

- **Android and Linux desktop:** **Done** and **Not real** no longer ask for a typed line.
  Not real offers four reasons (Not mine, Already handled, Just a notification, Spam or
  marketing), each one tap; a note is optional. Closes from the app go to the assistant as your own
  verdict (`state_verdict`, a tool its scheduled runs cannot call), which it learns from.

### Changed — a slimmer Assistant board

- **Android and Linux desktop:** the board above the Assistant chat is one line, such as
  "2 need you · 1 waiting on others", with **All** beside it. Tap the line to list what
  needs you. "Need you" now means an open question, a reply ready to send, or something
  due within a few days, not every open item.

### Changed — My Day is now Assistant, with the board pinned in the chat

- **Android and Linux desktop:** the menu entry is **Assistant** and opens the Assistant
  chat. A compact board sits at the top of that chat with three counts (Your call,
  Working on it, Waiting on them) and the top three items that need you; **All** opens
  the full list, which is also titled Assistant now.

### Added — send a drafted reply

- **Android and Linux desktop:** a reply the assistant drafted can be sent from the app.
  Send is offered only when the draft is current, has no blanks left to fill and answers
  a real person's mail. One confirmation shows who it goes to (taken from the mail it
  answers, never from the draft) before anything is sent. After it is sent, the item
  shows as waiting on them.

### Added — a chat per issue, and a + for anything new

- **Android and Linux desktop:** tapping an item on My Day (or on a card) opens that
  item's own chat, which already knows what it is about. The + on My Day takes one line
  ("What do you need?"); the assistant adds it to the board, opens its chat and files it.

### Added — cards in chats

- **Android and Linux desktop:** the server can now post a card into a chat (a morning
  briefing, an update about an issue, or something that needs your yes) and the app
  draws it as a card instead of a plain reply. Its buttons are the issue's own from the
  board, so an answer given elsewhere shows as answered. Tapping an issue opens its
  conversation. Format: `docs/CARDS.md`.

### Fixed — notifications when the app was not running

- **Android: a briefing or task notification now shows when Android had stopped the
  app.** A push that had to start the app counted it as already on screen, so the
  notification was dropped. It only showed when the app was still running in the
  background, which is why some mornings stayed silent.

### Added — macOS: context breakdown that works, Clear Context, and chat reload

- **macOS context:** the donut's breakdown came up empty — its list had no height inside
  the popover and collapsed to nothing, though the server sent every segment. It now
  lists each category with tokens and share, expandable to its parts. The donut is a
  proper hover target; right-click it for Compact and Clear Context. Clear asks first.
- **macOS reload:** a Reload button in the toolbar fetches only what changed (⌘R); its
  menu, or ⇧⌘R, replays the whole chat from the server. Both are in the Chat menu, with
  Compact and Clear Context. Reload Session List keeps its menu item but loses ⌘R.

### Added — My Day says when a row is waiting on someone else

- **Android and Linux desktop:** a row you have already acted on (you wrote back, or the
  assistant sent something for you) stays on My Day but now says "Waiting on them since
  …" instead of looking like it still needs you. Their answer brings it back. Needs an
  assistant-state that marks such rows; an older server sends nothing and rows look as
  before.

### Fixed

- **A thread chat no longer gains another "Thread …: this chat is that area's own
  conversation" block each time it is opened.** The note was looked up under a key its
  own text never contained, so it was never found and was written again. Copies already
  in a chat stay; no new ones are added.
- **A thread chat's assistant knows when a row is waiting on someone else.** The row's
  note now says "waiting on them since …", so it does not offer to redo what was done.
- **Reopening a chat no longer shows replies above the messages they answer.** When a
  reopen caught up on rows this device had not seen (a note another writer added, your
  own prompts under their server names), the new rows were placed below every reply and
  tool step the device already held, so the turn read as prompts with no answers until
  a reload. Rows the device keeps now take their new position before new rows are
  placed, and a catch-up that would reorder kept rows repaints instead. All clients.
- **Opening a chat on a cold start with nothing cached no longer fails** with "cwd must
  be an absolute path". The chat's folder was looked up before the connection that could
  answer; it now falls back to the folder the app is connecting with.

### Added — My Day shows work the assistant prepared

- **Android and Linux desktop:** a My Day row can now carry prepared work from the
  server's assistant: a reply drafted for you, the steps to get the thing done, or the
  choices with what each costs. It shows as a block on the row, four lines until you
  expand it. **Copy** puts the text on the clipboard and records it as used; **Dismiss**
  removes it. Nothing is sent from here. The block is dimmed and says so when the row
  has had news since the text was written, and warns when the mail it was written from
  asked for something other than an answer.
- **Core:** `prepared_decide` (C ABI `grouse_prepared_decide`) records the verdict
  against the hash of the text the card showed, so a tap on a card drawn before the text
  was rewritten is refused by the server. Needs an assistant-state with `state_prepared`;
  an older server simply sends no prepared work.

### Added — a mark on chats with a turn still running

- **Android and macOS:** a chat whose turn is still running while you look at another
  chat shows a small spinner in the chat list (drawer, project cards and roam on the
  phone; the sidebar on the Mac). It covers turns this device started and left, and turns
  it picked up from another device by opening the chat. The server's session list says
  nothing about runs, so a turn another device started in a chat this device has not
  opened is not marked.
### Changed — Android: the pull-up reload fetches only what changed

- **Android:** pulling the handle under a chat now gets new messages without
  re-downloading the chat; pull further (the bar widens and changes colour) or hold the
  handle to replay the whole chat from the server. Each reload shows a short notice, so a
  chat that was already current does not look like a dead gesture. Safe as the default
  because the core checks the server's message count before it skips a replay, so
  messages another device added are fetched.

### Changed — macOS: a cleaner composer and sidebar, and adjustable chat text

- **macOS composer:** the text sits in a rounded box with its controls underneath:
  attach (📎, or drop files on the box), the model picker (moved out of the toolbar),
  the context ring, and a larger round Send button that becomes Stop while a reply runs
  and nothing is typed. Stop left the toolbar; ⌘. stops too.
- **macOS sidebar:** two tabs, Chats and Roam. Chats has a collapsible Projects section,
  one card per project, then a collapsible Chats section; Roam has one card per peer and
  an Add Roam Peer button. Chevrons are larger and on the leading side, and counts stay
  clear of the scroll bar. Opening a chat shows its tab and expands what holds it; ↑/↓
  still walk the list.
- **macOS chat text size:** View ▸ Bigger Text / Smaller Text / Actual Size (⌘= ⌘- ⌘0),
  or Settings ▸ Chat. Scales messages, thinking, headings and code (10–24 pt).

### Changed — macOS: Return sends the message

- **macOS:** Return in the composer sends (it was ⌘↩). ⌥↩ starts a new line, and a
  pasted paragraph keeps its line breaks. The field takes the next message without a
  click.

### Fixed — the advisor no longer talks over you

- **A prompt of yours supersedes the review of a turn you have left.** Every
  human send bumps the chat's advisor epoch and drops the notes it was holding;
  a review that finishes afterwards is discarded before it becomes a row, and a
  review call still running is cancelled on its hidden session. A follow-up turn
  already on the wire is cancelled too, so it can never answer beside your
  message.
- **The follow-up marker is captured when its turn seals**, not read from live
  state at review time: taking it at review time meant whichever turn was
  withdrawn next consumed it, so a prompt you sent in between went unreviewed and
  the agent's answer to the notes was reviewed in its place.
- Measured in one dev chat (2026-12-10/11): **85 of 85** advisor notes were
  delivered as a second user message immediately before the reader's own — never
  answered as a turn of their own. Staleness is narrower than that: of the eight
  sampled, two were about a non-latest turn, and four assistant replies over the
  chat say so outright.

### Fixed — Android: tapping a reply notification no longer opens a blank chat

- **Android:** send a prompt, leave the app, tap the "Grouse replied" notification: the
  chat came up with the right title and no messages, and stayed that way until the app
  was restarted. The tap opens the chat that was left on screen, and the open cleared
  the list before asking the core for it. The core sends an open as the difference from
  what the client shows, which for a chat it is still showing is nothing. Opening the
  chat already on screen now keeps its rows. Measured on a phone, with a turn that
  finished in the background.
### Fixed — a push with no text no longer shows raw JSON

- **Core (notifications):** a pushed envelope whose `text` was empty or missing was
  shown with the whole JSON body as its message, on every client. Measured on a phone:
  `{"type":"notify","text":""}` arrived as a "Grouse briefing" reading exactly that. The
  parser used the raw body as a stand-in for any empty text, so the rule that drops an
  empty push could never apply. Now a briefing or task with no text is dropped, and a
  turn with no text (which the envelope allows) reads "The reply is ready." A body that
  is not an envelope at all still reaches the user as before. Needs `just android-libs`
  to reach the APK.

### Fixed — roam reconnects promptly after returning to the app

- **Core (roam):** a roam dial that was already running when the app came back to the
  foreground kept waiting out its 30 s timeout, so the peer was ready long after the
  main connection was. Measured on a phone: main back in 1.6 s, roam in 29 s; the dial
  after the stuck one took under a second. `roam_network_changed()` used to wake only a
  peer asleep between dials. It now also restarts a dial that is still running once it
  is 3 s old. A younger dial keeps the rest of those 3 s, so a burst of network
  callbacks does not restart a dial that is about to land. Needs `just android-libs`
  to reach the APK.

### Fixed — Android: the main connection comes back after the phone sleeps

- **Android:** with a roam chat on screen, a main connection that dropped while the
  phone slept never came back: the chat list went stale, and opening a main chat sat on
  "Loading conversation…" until the app was restarted. The foreground return asks for
  the wire only (it must not bind a chat over the roam one), and with an unchanged
  configuration that request dialed nothing while still marking the app as connecting,
  so every later open queued behind it. The core used to hide this by retrying forever;
  since it stops after six attempts, the app has to dial. It now does.

### Fixed — Android: roam connects again with a VPN up

- **Android:** 0.3.56 gave the core the JVM so iroh could read the phone's own DNS
  servers. A VPN network on Android can report an empty server list, and iroh uses a
  list it read successfully as it is, so roam resolved nothing and every dial timed out
  after 30 s. Measured on a phone: five failed dials with the VPN on, connected 14 s
  after it was turned off. The app no longer installs the context, which restores the
  earlier behavior (public name servers). The entry point stays in the core, unused,
  until the roam endpoint can be given fallback servers.

### Fixed — a turn running on another device shows as working, and finishes

- **Core:** opening a chat whose turn another device started marked it as working and
  then never released it. goose streams a turn only to the connection that sent the
  prompt, so the second client was told the run existed and nothing after that: no
  rows and no end. The chat stayed on "working" (and on Android kept its wake lock)
  until it was reopened. The core now follows such a run by asking the server about it
  every 3 seconds. Messages the server has saved since the last look are merged in as
  the turn goes, and when the server stops reporting the run the reply is fetched and
  the turn ends as any other does. Checked against the live server with two
  connections: the second one showed the reply and released the chat when the first
  one's turn finished.
- **Core:** a reload works during such a turn. A chat that had picked up a run answered
  every reload with "turn in flight, keeping the live store" and fetched nothing, so a
  message another client had sent could not be loaded until the app was restarted
  (read from a phone's own log on a roam chat). Keeping the store is right only for a
  turn streamed to this client, where the store is the one copy of the reply. A turn
  streamed elsewhere is now opened and reloaded from the server like any other chat.
- The reply does not stream word by word on the second device. goose does not send
  it there; it appears when the server has saved it.
- The turn-state line reads "running on another connection" for such a turn.
- No client change and no new FFI method: the clients already show a chat as working
  when the core announces a run.

### Fixed — Android: roam uses the phone's own DNS servers

- **Core, Android:** iroh reads the active network's name servers through JNI, and
  nothing had given the core a JVM to do it with, because the app reaches the core
  through JNA. Each attempt panicked ("android context was not initialized"); iroh
  caught it and used public name servers instead, whatever network or VPN the phone
  was on. The core now has one JNI entry point, called from `Application.onCreate`,
  that installs the JVM and the application Context. A library built before this
  change has no such symbol; the app logs that and carries on as before. **Withdrawn
  after 0.3.56** (see "roam connects again with a VPN up"): the entry point remains,
  the app no longer calls it.
- **Android:** the core log mirror to logcat (`GrouseCore`) stopped for good once the
  core had recorded a panic, because the panic text is always the last line and the
  mirror tracked "the last line seen". Timed lines and panic text are now tracked
  apart, and the log is also mirrored when a turn ends.

### Fixed — a chat no longer re-downloads itself from the start

- **Core:** when the server reported a change to the chat on screen, the app cleared it
  and replayed the whole conversation. The trigger was the session's "last updated" time,
  which every load moves, including this app's own background history pages and another
  device merely opening the chat. On a long conversation over Roam that was a blank
  screen and then minutes of old messages. The check is now the message count, and the
  catch-up fetches the recent tail and merges it into the rows already shown.
- **Core:** the reconnect loop backs off again. Each retry reset its own attempt count,
  so an unreachable server was dialed every half second for as long as the app lived
  (120 dials a minute, measured on a phone in the background). It now waits 0.5 s, 1 s,
  2 s, 4 s, 8 s, 15 s and stops.
- **Core:** a chat that was opened and closed within one server round trip could have its
  saved transcript deleted by the stamp probe answering into the cleared store.
- **Android:** the core's own log lines are copied to logcat (`GrouseCore`), and Roam link
  status changes are noted, so `adb logcat -s GrouseTurn GrouseCore` shows why a chat
  reloaded.

### Fixed — Android: a notification tap shows the chat at once, at its newest message

- **The chat is on screen before the connection is.** A chat tapped while the
  app was still connecting (a notification on a cold start, a tap right after
  unlocking) showed the empty new-chat page until the connect finished. Its
  saved rows are now painted immediately, and the connect fills in what is new.
- **A launch from a notification resumes that chat directly.** It used to bring
  the connection up with nothing bound, then open the chat as a second step; the
  chat is now bound by the connect itself, so the message the notification
  announced arrives one round trip sooner.
- **A Roam chat's notification works from a cold start.** Saved Roam connections
  were only dialed once the drawer's Roam tab had been shown, so a tap before
  that opened a blank chat with a spinner that never ended. Opening a Roam chat
  now dials the saved connections first, and a chat on a connection this device
  does not have says so.
- **A Roam chat is painted before its connection is up** (core): its saved rows
  no longer wait for the dial to finish.
- **The chat opens at the newest message**, not at the place last scrolled to,
  when a notification brought you there.
- Core: `load_cached_transcript` leaves a chat alone when the client already
  shows it, a turn is running in it or a load holds it, and sets the "older
  messages" cursor from the saved file.

### Fixed — a reopened chat no longer gains a second copy of a message

- **An unchanged chat is not re-fetched behind your back.** An open whose cache
  is current asks the server for one message, and the server answers with how
  many it left out. The core read that count as history the device lacked, so
  every unchanged chat was marked "more on the server" and re-downloaded in the
  background on every open. A cache that already reaches the start of the
  conversation now owes nothing.
- **A message sent from this device is not added a second time.** That
  background fetch dropped rows the chat already held by comparing row ids, and
  a prompt sent from this device is held under a local id until the server names
  it — so the server's copy went in as a new row at the top of the chat. The
  comparison now covers the server's id, every call in a run of tool calls, and
  an unnamed prompt's text.
- **Caches that already hold a duplicate are dropped** (transcript cache v9);
  each chat reloads once.
- **A cached chat paints before its folder is looked up.** A chat this process
  had not been told the folder of (one it created) waited a `session/info`
  round trip before its first row, about 0.75 s on a good link.
- The turn log records every main-wire open (`open <id>: plan(...) -> ask(...)`),
  as it already did for a peer's.

### Changed — Android: going back to a recent chat shows it at once

- The rows of the six chats most recently left stay in memory with their list
  keys. Going back to one puts them on screen in the same step as the tap, and
  the core's paint that follows replaces each row with an equal one, so nothing
  is cleared, re-keyed or redrawn when the chat has not changed.

### Fixed — a model change survives a roam blip instead of alarming

- **A config pick is now queued per chat, and re-sent when that chat's link
  returns.** It used to be queued against no chat at all, so a pick parked while
  a peer was reconnecting (or parked after failing) could be applied to whatever
  chat happened to be on screen when a connection came back. A pick belongs to
  the conversation it was made in.
- **A dropped link is no longer reported as a refused change.** `set_config_option`
  failing for any reason produced "model change didn't reach the session", which
  is what a roam chat showed for an ordinary network blip: the peer never saw the
  request, so it had refused nothing. When the endpoint is still ready, the pick
  is now retried once inline; when it is not ready, the pick is parked and
  delivered by the ready-flush, silently. Only a connected peer that refuses both
  attempts is a real failure.
- **The alert carries the endpoint's error.** It used to say only that the change
  did not reach the session, so "slow", "session not found" and "invalid model"
  all read the same. The message now ends with the error text, and is written to
  the turn log as well.

### Fixed — Android: a Roam link that dropped in the background comes back quickly

- **The roam endpoint is told when the network changes.** iroh cannot see
  Android's network changes from native code, so after a Wi-Fi/cellular switch
  or a background freeze (now that an idle app holds no foreground service) the
  endpoint kept its old paths and relay connection, and every re-dial waited out
  a 30 s timeout. The app now reports each default-network change and each
  return to the foreground (`roam_network_changed`).
- **A peer asleep between re-dials dials again at once** on those events,
  instead of sleeping out a backoff that began before the phone was frozen, and
  its retry budget starts over.

### Fixed — Android: tapping a chat shows it, with no spinner or jump

- **No spinner on a cached chat.** Every tap showed "Loading conversation" until
  the core's paint arrived, and the top bar read "Loading… N" until the chat
  reported open, up to seconds after its messages were on screen. A tap now
  shows nothing for up to 300 ms; the spinner appears only if nothing has
  painted by then (an uncached chat), and the top bar only when the core
  reports replay progress.
- **No jump after the chat appears.** The open answer used to scroll the list
  back to where you left it, even if you had started scrolling since the
  paint. Your place is restored once, when the chat paints.
- **A repaint keeps your place.** A repaint of the chat on screen (a catch-up
  that fell back to a full repaint, a merge gap) kept the same messages but
  gave every row a new list key, so the list rebuilt and lost its position.
  Rows keep their keys, and the repaint lands in one frame.

### Fixed — a chat that moved on a lot shows its newest messages, not a reload

- **A merge gap no longer reloads the whole chat.** When a chat gained more than
  100 messages since it was cached, the catch-up tail did not meet the cache and
  the core cleared the chat and loaded all of it in one request (4.4 s for 2,110
  messages, with a loading bar, and an empty or older chat if it failed). Now
  the newest tail is shown in place of the stale cache, and the older history
  fills in behind it page by page, as it does for a chat opened for the first
  time. Measured on goose.gauvin.id with a cache cut 270 rows short: one cache
  paint, one repaint of the newest messages, no whole-chat request.
- **Fetched history is kept.** Each page of older history is saved to the cache
  as it arrives, instead of only once the whole chat was paged in, so reopening
  a half-filled chat no longer paints the history away and fetches it again.

### Fixed — opening a chat paints once, and catching up sends only what changed

- **A chat is painted the moment it is opened, every time.** Switching back to a
  chat the core already held painted NOTHING until the load finished (1.5 s on a
  small chat): the core skipped the paint as "identical to what is shown", but
  the client had been showing another chat. The skip now only applies while the
  chat stays on screen.
- **The catch-up behind the paint ends in a delta, not a repaint.** A replay
  used to end with `Reset` + the newest 60 rows — twice after a merge — so the
  list cleared and redrew the same rows on every open. It now sends only the
  rows that are new, changed or gone, and nothing when nothing changed. Tool
  rows keep their ids through a replay (goose renumbers them on every load), so
  an unchanged tool call is not sent again under a new id.
- **No loading bar for a chat that is already on screen.** Progress events are
  only sent when the client has nothing to show yet; a cached chat's bind or
  catch-up reports nothing. Measured on goose.gauvin.id with grouse-spike: every
  open is now one paint (0 ms for a small chat, 24 ms for a 2,110-message one)
  and no progress events, against Reset + rows up to three times plus a stream
  of progress ticks before.

### Fixed — switching back to an unchanged chat no longer re-fetches it

- **The cache is judged current by message count, not `updatedAt`.** The server
  has two `updatedAt`s: `session/list` reports when the chat was last active, and
  `session/info` reports when its row was last written — which every open moves.
  The cache was stamped from one and compared with the other, so it was never
  current: every open, even a switch back to a chat left seconds earlier, merged
  a 100-message tail and repainted. Both replies carry the same
  `_meta.messageCount`, and it moves only when a message is saved, so the cache
  is now stamped with that. Measured on goose.gauvin.id: a switch back to an
  unchanged chat went from 1.37 s with three repaints to 0.53 s with one; a
  restart paints a current cache in under a millisecond; a 2,110-message chat
  whose cache used to trigger a 4.4 s whole-chat rebuild opened in 0.7 s once
  re-stamped. Existing caches carry old timestamps and are treated as stale once,
  then re-stamped; no cache-version bump.
- **A chat another client wrote to is still caught.** The count moves, the open's
  `session/info` check sees it, and the open merges the tail as before.

### Changed — opening a chat no longer flashes a loading bar

- **The bar is armed, not shown.** Every open used to raise "Loading…" at the moment
  of the tap — on roam unconditionally, on main as soon as the core reported a
  bounded merge — so a chat whose cache painted instantly still flashed a reload
  over a transcript that never left the screen. It now appears only if the open is
  still outstanding after 300 ms; the core's open answer, a replay's `done`, a
  failure, or a lost wire disarms it. An explicit Reload still shows it at once,
  because there the user asked for it.

### Fixed — an advisor note no longer vanishes before it is read

- **The notes are client-only rows, and every repaint used to delete them.** The
  transcript cache is written when the turn ends — before the review that raises a
  note — so no cache ever contained one. A reopen, a restart, or the resync the
  follow-up turn itself triggers then repainted the store from that cache (or from
  the server's history, which never holds a note), and the row was gone while the
  model had already answered it. That is the "the advisor message arrives but does
  not render" report: the advice was delivered, then silently erased.
- **Two changes.** A note is written into the cache as soon as it is raised, with the
  freshness stamp the turn end decided (a note landing later says nothing about
  whether the server's rows moved). And the store now remembers each note with the id
  of the row it followed, re-inserting it there after a cache paint or a replay merge
  — so it stays between the turn it is about and the answer to it. Two store tests
  pin both paths, and a full replay from the server still cannot resurrect an old
  note, because the server never saw it.

### Changed — the phone no longer carries a permanent notification

- **Android's ongoing "connected" notification is gone.** It came from a foreground
  service held for any live wire, so it appeared whenever the app was backgrounded and
  lasted as long as the connection did — the shape no other chat client has. The
  service is now gated by one rule (`ConnectionManager.syncService()`): it runs only
  while there is work a freeze would lose — a turn still on the wire, or a prompt
  already sent and still queued — **and** only while the app is not visible. Returning
  to the app stops it even mid-turn, because a visible process cannot be frozen. The
  notification it carries is retitled "Finishing your reply…" for the one case that
  actually shows it: you left the app with an answer still streaming.
- **"Keep Connection Alive" is removed with it** (Settings → Instance). It only ever
  bought a permanent notification, and an idle socket in the background is not
  something a phone should be asked to pay for: a dropped idle wire reconnects on the
  next foreground return, and UnifiedPush is the path that wakes a sleeping app. The
  battery-optimization row stays — starting the service as you leave mid-turn is one
  of Android's documented exemptions from the background-start restriction. If the OS
  refuses that start anyway, it is retried twice (2 s apart) before giving up: the usual
  cause is a race at the visible→background edge, and abandoning the hold there would
  freeze a reply that is still streaming. A refusal is a turn-log line, never a crash.


### Fixed — the roam open paints before it probes the peer

- **A roam chat no longer waits on a freshness probe before it shows anything.**
  The peer transport verified the cache against `session/info` *before* it
  painted, and a fresh cache is exactly the case that gets verified — so every
  up-to-date open sat blank for one round trip (up to the 30 s control-call
  timeout on a peer slow to wake) and then filled in, which is what read as
  "it reloaded from scratch". It paints from the cache first now and re-paints
  only when the probe finds the chat has moved; the downgrade re-arms the same
  rows as a merge base, so the overlap cannot double the newest turn. The main
  wire already worked this way, which is why local chats felt instant while roam
  occasionally did not.
- **The merge-gap rebuild still exists, and is still a whole-session load.** A
  chat that gained more than the 100-message merge tail since it was cached
  cannot be spliced, so the core clears and rebuilds it — correct, but it is the
  other way an open can look like a cold start.
- **The turn log now records the paint verdict.** Every shared open writes one
  line — whether a cache was found (`hit`/`miss`), what the plan believed, and
  what verification decided — and a merge-gap rebuild writes its own. "It
  reloaded from scratch" is answerable from the app (Developer diagnostics →
  Turn log) instead of by guesswork, and a `cache=miss` points at the save path
  rather than at the paint.

### Fixed — a turn that is still working no longer looks idle

- **The desktop's "working…" footer comes back between tool calls.** It was hidden
  whenever the newest row was a labelled tool chip, and a chip keeps its label after
  the call it names completes — so a turn whose last call had finished and whose model
  was still thinking showed nothing at all. Opening a chat that was running elsewhere
  (grouse#62) read as a finished chat the moment its chip got a name. The chip now
  stands in for the footer only while it is BOTH labelled and still `in_progress`
  (`MessageListModel::lastLive` plus `lastSummary`); the unit test keeps the two facts
  apart, so a kept label can no longer stand in for a live call. The incremental paint
  path re-emits both tail properties now as well, so a reload cannot strand the footer
  on the previous chat's state.
- **The phone says "Grouse is working", not "Grouse is thinking".** Same indicator,
  honest word: it marks a turn in progress — including one adopted from another client
  — and says nothing about what the model is doing internally. Both clients now use
  the phrase. (Android already kept its newest tool chip pulsing for the whole run;
  the desktop was the client that went quiet.)

### Added — a chat running on another device is a chat you can steer

- **Adopting a turn in flight (grouse#62).** `session/info` now reports the live
  `activeRunId` (goose 1.62), and the core seeds turn state from the probes it already
  makes — on open and on resync. Open a chat whose turn is running on the desktop and it
  reads as running here: Stop and Steer are available, and a typed message is parked as a
  steer instead of being sent into `session already has active run`. Probes only ever
  *start* a run they find; ending one stays notification-only, because a probe reply is a
  snapshot that can predate the notification reporting the turn we hold.


### Added — the desktop catches up with the phone

Every item the phone gained above now exists on the desktop, and the C ABI grew to
carry the one thing it was missing:

- **The model picker is list-first** (`ui/ModelPickerDialog.qml`): one button on the
  composer strip (and on the landing page) opens provider chips, a model search and a
  checked model row, with thinking effort as a segmented row. The stacked
  provider/model/effort combos are gone.
- **The advisor's model is chosen the same way**, globally in Settings → Dev and **per
  roam endpoint** (a gear on that endpoint's sidebar header). The pin is that server's
  config, never this client's, so an endpoint's picker reads and writes THE ENDPOINT
  (`config_read_for/upsert_for/remove_for`).
- **`on_peer_providers` is now a C ABI slot (ABI 26)**, so the desktop can list an
  endpoint's own providers and models instead of typing a provider/model blind. The
  request half (`grouse_unstable_providers_list_for`) already existed; only the answer
  had nowhere to land.
- **New chat is one row with a Dev switch**, not a two-item dropdown: a plain chat is
  the default and costs one click, and the label says which chat the row will make.
- **A steered message keeps its card**, labelled "steering…" with a spinner, until the
  text lands in the transcript or the turn ends and it reverts to the queue.
- **Send clears the composer first**, then runs the (blocking, image-rescaling) core call
  on the core worker, so a slow send cannot be mistaken for an unsubmitted one.
- **A chat whose project is missing from the list falls under CHATS** instead of under a
  header named after a raw id (only once the project list is known, so a reconnect does
  not shuffle filed chats for a moment).
- **Answerable decision cards on My Day.** The card's options are its actions; the
  desktop draws them exactly as the phone does. This also fixed the CORE half: the
  projection dropped `meta` (payload bulk) and with it `meta.decision`, so the phone's
  buttons had been wired to a field that never arrived. The decision is now lifted to a
  top-level `decision` before `meta` is dropped.
- **Drawer search.** Filter the session tree by title or snippet (Ctrl+F); groups with no
  match disappear and collapse is ignored while a filter is set.
- **A private CA**, chosen as a PEM file, handed to the core as `ca_cert_pem` — the
  phone's field, in the desktop's idiom. An empty or unreadable file degrades to normal
  WebPKI verification, never to trust-all.
- **The vision pre-check before sending photos**, with "this model reads images — don't
  ask again" remembered per model. Sending an image to a model that cannot read it hangs
  the turn (LocalAI without an mmproj), and the name heuristic is only a guess.

### Fixed — a server-global question is asked of the server, not the chat

- **Projects no longer vanish from the drawer when a roam chat is open.** The catalog RPCs
  (projects, skills, recipes, schedules, providers, operator config) resolved the *displayed*
  session's connection, so a peer answered them; the drawer then painted the peer's list. They
  ask Main now, falling back to a peer only when there is no main wire at all.
- **Skills and Recipes stop failing with a server error** for the same reason: they were asking
  the peer that happened to be on screen.
- **Background-work lanes are named for the work.** A delegate lane read `delegate` above a
  clipped JSON blob; it now takes the run's phase label, or the same "Delegating …" register the
  transcript chip uses.
- **The drawer's project chevron pointed the wrong way** in both states, and **a chat whose
  project is no longer in the list rendered nowhere** — it now shows under CHATS instead.
- **Sending a photo no longer freezes the composer.** The draft clears immediately and the
  image rescale runs off the UI thread, so the send button reads Stop in the same frame instead
  of a beat later — the cause of the second tap that stopped the turn.
- **A steered message keeps its card, labelled "steering…",** until the text lands in the
  transcript or the turn ends; a steer that does not land returns to the queue instead of
  taking your text with it.

### Changed

- **Settings helper text is one factual line.** The long paragraphs under the boundary, the
  advisor and the assistant stack restated the control and argued for it; the facts stay (what
  turns off, which server is required, the TLS warning) and the rhetoric does not.
- **Draft images are thumbnails.** Attach several at once (multi-select) and see the photos, not
  "image 1 · image/jpeg · 84 kB".
- **The model sheet is list-first:** current selection in the header, search, provider chips,
  model rows with a check, effort as a segmented control.

### Added

- **New chat is one row with a Dev switch**, replacing the two-item dropdown that made a binary
  choice cost two taps.


### Added — decisions with one-tap answers

- **A question can now carry its answers.** `state_ask` puts a card on My Day with two or three
  options and what each one does; `state_answer` records the choice, closes the question, and
  returns the chosen option's effect. A decision is an item of kind `question` with its options in
  `meta.decision`, so it inherits the board, dedupe, snoozing and closing rather than inventing a
  second lifecycle.
- **My Day draws the options as buttons** on a decision row instead of Done/Snooze/Not real; one
  tap answers it (Android). Desktop compiles the new symbol and gets the card when its My Day is
  next touched.
- **The answer is durable.** The card lives on the board, not only in a notification: missing the
  push leaves the question waiting, and the recorded choice is what the next run acts on.


### Changed — summaries are written WHILE the turn runs, and read correctly

- **The advisor's hidden session now gets only the `developer` extension.** It needs to look —
  read, grep, list, and open `.grouse/ADVISOR.md` — and nothing else; inheriting every enabled
  extension made the first review of a session cost **99,674 input tokens and 55.7 s** (measured
  2026-12-05). The minimal set is **3,402 tokens and under 3 s**, with a one-shot fallback to the
  default set on a server that refuses the extension shape.
- **The label summarizer's hidden session now asks for NO extensions.** goose attaches every
  enabled extension (and its tool schemas) to a new session by default, so the first label of a
  session cost **99,674 input tokens and 55.7 s** (measured 2026-12-05) — that is the real "they
  take far too long". With `enabledExtensions: []` the same request is ~2,300 tokens and under
  3 s. It also removes any chance of the hidden session calling a tool and waiting for an
  approval no client can answer.
- **The open phase is labelled mid-turn.** Labelling only phases that had already closed meant a
  silent loop — the common case — learned its name after `run_ended`, so the previous turn's
  summary appeared just as the next one started. Every tool call now schedules a debounced pass
  for the phase it landed in (700 ms), capped at three attempts per phase and 1.5 s apart, so a
  15-call loop costs a few model requests instead of one per call. A phase already labelled while
  the turn ran is rewritten at the end only if it has GROWN since, so it is not paid for twice.
- **Provisional labels are readable immediately.** The chip's first label came from the first
  sentence of the thinking, split at the first full stop — so "TCP to 1.1.1.1:443 fails" became
  the chip label "TCP to 1". A full stop now ends a sentence only when whitespace follows it, so
  addresses, versions and filenames survive. Lead-ins ("Let me…", "I'll…", "First,…") are
  stripped, a phase opened by narration uses that narration when there is no thinking, and a
  phase with neither names itself from the call ("Running git push origin main") instead of a
  bare `shell`.
- **The label session no longer drags every extension into its prompt.** goose attaches each
  enabled extension and its tool schemas to a new session; the hidden labeller inherited all of
  them, so the FIRST label of a session was **99,674 input tokens and 55.7 s** (measured). The
  session is now created with `_meta.enabledExtensions: []`: the same request is ~2,300 tokens
  and under 3 s, and the hidden session can no longer call a tool and wait for an approval no
  client can answer. This is the bulk of "the summaries take far too long".
- **The label prompt carries the turn's request** (`turn_ask`), the phase's narration, and its
  sampled thinking, and asks for a ≤6-word intention ("Checking your calendar for tomorrow",
  "Reconciling the 3pm conflict"). That is what makes a label say what the step was FOR rather
  than which tool it used.
- **Labels are applied only when the reply covers every phase exactly once.** They are matched to
  phases by position, so a skipped, merged or renumbered item used to put a line on the wrong
  chip; a mismatched reply now leaves the provisional labels in place.
- **An operator can pin a cheap model for labels** with `GROUSE_LABEL_MODEL` /
  `GROUSE_LABEL_PROVIDER` on the goose host (the advisor's key shape). Unset keeps the chat's
  model; a small local model answers in tens of milliseconds instead of a second or two. A
  reasoning label model gets `thinking_effort=off` on its hidden session when the session
  offers it — a thinking model spends the whole label budget reasoning and answers with an
  empty string otherwise.
- **One progress line, not two.** Android hides "Grouse is thinking…" once the newest chip has a
  label (the chip pulses even between calls); desktop hides its "Grouse is working…" footer via
  `MessageListModel.lastSummary`.


### Changed — a tool run is a PHASE, not one chip per thought

- The transcript opened a new run on every **thinking burst**. goose thinks before nearly every
  tool call, so a turn rendered as one chip per call — a wall of chips that read like a log
  ("Read file", "Ran rg", …) instead of the turn's intentions. A step is now the calls **between
  two visible messages**: the model's own narration is the semantic boundary. A turn reads as
  "Looking up the game time" → narration → "Changing the grouping rule". A phase that grows past
  15 calls is split, so a very long silent loop still reads as a few chunks rather than one
  opaque chip.
- **The model-written label now sees the whole phase.** A phase's thinking is sampled one line
  per burst (600 characters) instead of the first 400 characters of the joined text, so the label
  reflects the arc of the phase rather than the sentence it opened with.
- **A phase that closes while a labelling pass is in flight is queued, not dropped.** The pass
  used to return early, which left the turn's last step on its provisional label for good — that
  is why a previous turn's summary sometimes seemed to arrive (or never arrive) as the next turn
  started. The finishing pass drains the queue, so every phase is rewritten. The final phase's
  label still lands just after the turn ends (the inference runs after `run_ended`), but it is now
  one chip per turn instead of one per call.

### Fixed — the provider list was never ASKED for on a peer chat

- `onReady` fetched the provider inventory and the global extension catalog **inside the
  main-only branch** (`currentRoamPeer == null`). A chat owned by a roam peer skipped both, so
  `providers` stayed empty and the Model sheet fell back to the current provider — the real
  reason a Phaethon chat offered only "OpenCode Go". The provider call was fixed to route to
  the chat's owner in 0.3.32; nothing was asking.
- Both are now fetched for every ready session (core routes by the chat on screen), and the
  Model sheet refreshes the inventory itself as it opens, so a chat opened before the wire was
  up still fills in.

### Fixed — every connection-level screen now talks to the agent you are looking at

- **Extensions, sources (projects/skills), recipes, schedules, providers and dictation all
  resolved the MAIN wire** (`spine::current_conn()`). On a roam-only client — a phone talking
  to a host agent over iroh, no WebSocket at all — every one of them was empty or wrote nowhere.
  The provider list was the visible one (0.3.31); the rest was the same bug behind other
  screens.
- They now ask `control_conn()`: the chat on screen's owner first (a `roam:` display id routes
  to its peer), then the main wire, then any live peer.
- **Key/value config is the deliberate exception** (`main_or_peer()`): the push endpoint the
  notifier reads and the advisor pin are operator plumbing, so one key must not have two homes
  depending on which conversation is open.
- **A parked server request is connection-agnostic.** Answering a recipe form or an elicitation
  was behind a `current_conn().is_none()` guard, so a roam-only client could never answer one.
  The guard is gone; the disconnected-and-no-waiter case stays silent, which is what the
  `grouse-unstable` no-op contract asserts.

### Fixed — the provider picker on a roam-only client showed only the current provider

- **`providers/list` and `supported-models/list` asked the MAIN wire, which a roam-only client
  does not have.** The phone connected to a host agent over iroh got an empty inventory, and the
  Model sheet fell back to just the current provider — which read as "gauvin.id is not
  configured on that host". It is: the host's `providers.gauvin-id` block landed at 11:05 and the
  agent restarted at 11:11 with `LOCALAI_API_KEY` in `roam.env`.
- Both now resolve through `control_conn()`: the chat on screen's owner first (a `roam:` display
  id routes to its peer), then the main wire, then any live peer. The registry follows the same
  resolver pattern as the peer lookup, so the shim still holds no Core handle.

### Added — grouse-tools is one installable extension, and the core can meet it

- **`ccgauvin94/grouse-tools`**: every server-side grouse feature behind ONE MCP extension —
  attachments and notify in-process, the assistant-state tools proxied — with a
  `goose://extension` one-click deeplink (`install.html`), a Containerfile, a rootless quadlet
  and a stdlib contract test. `assistant-state` stays its own store; unset
  `ASSISTANT_STATE_URL` simply means no state tools, so it installs on a goose host with no
  assistant.
- **The core retries the merged prefix once.** goose namespaces a tool by its extension block,
  so the one block makes everything `grouse-tools__<tool>` while the shipped clients still ask
  for `assistantstate__…`, `notify__…` and `attachments__…`. `Core::call_grouse_tool` now
  rewrites the name on a "tool not found" answer, retries once, and remembers which prefix
  works per session — so one block works with released clients, and the three legacy blocks
  keep working alongside it.

### Added — one boundary switch between a goose client and grouse

- **`Grouse features`** (Settings, both clients) is the project boundary: everything this
  client offers that stock goose does not. Each client persists it and pushes both levels into
  the core, which enforces them (`Core::set_features`, `Core::set_assistant_stack`; ABI 23).
- **Off is a plain goose client.** The core refuses the extra calls — My Day's
  `assistantstate__*`, the thread map and its notes, the area timeline, the sensitivity readout,
  `open_thread` and the Assistant chat's entry points, the dev advisor, the tool-run labels —
  and `session/new` stops writing `grouse.mode` / `grouse.project` tags. The clients hide My
  Day, the Assistant entry points and the thread UI, do not register for push, and refuse
  notifications.
- **Nothing a stock goose server provides is gated**: ACP, the `_goose/unstable/…` methods
  (all present in stock 1.59), recipes, schedules, sources, projects, provider config, MCP Apps,
  roam and dictation all keep working with the switch off.
- **Sub-switches under it**, so "goose plus my extras" is expressible: the assistant stack
  (My Day and threads) is its own toggle, and the advisor and the tool-run labels keep theirs
  (each now ANDed with the master). Sub-switches are disabled in the UI while the master is off.
- Turning the master off forgets the in-memory thread map and board notes; the on-disk My Day
  paint is left for a re-enable but is never served while off.
- The docs now carry the boundary rule (`docs/NON_STANDARD.md` §6.0), which is what the
  audit's inventory is sorted against.

### Fixed — the review was reading an empty turn, so it invented work that was never done

- **The review's two inputs were both empty, for two unrelated reasons.** The reply was built by
  walking the transcript back and keeping rows whose role is `assistant` — but the store's agent
  role is `agent`, so the filter never matched and every review was told "the turn produced no
  reply text". The ask was read from state that `finish_turn` had already cleared, because the
  review task runs after the turn's cleanup. Together that is the review that claimed a turn
  which had answered at length had "told the user nothing".
- **The turn is now snapshotted when it seals** (`TurnSnapshot`: ask, reply, run ids, and
  anything the user typed while the turn ran), before `finish_turn` drains the queue — the point
  where the rows are final and the next turn cannot have started. The review and the run-labeller
  both read that snapshot, so neither can be handed the next turn's state by a queued send.
- **A steer is part of what the turn had to satisfy**, so it is carried into the prompt as its
  own section instead of being read as a turn boundary. That is what "steering completely fucks
  it up" was: a mid-turn `user` row sat between the turn and its reply.
- The turn log line now carries the sizes it reviewed (`calls`, `chars of reply`, `chars added
  mid-turn`), so an empty input is visible in the log instead of only in the advisor's prose.

### Changed — the agent answers the notes at once, and the turn is never drawn

- **The advisor comes back immediately: as soon as a review carries a `concern` or a `blocker`,
  the core sends ONE follow-up turn** carrying the notes and asking the agent to fix what is
  right, say in one line why where it is not, and not repeat its previous answer. No waiting for
  the user to type, and no extra turn when the review is only `nit`s.
- **That turn is invisible.** ACP can only make the agent run through `session/prompt`, which is
  always a USER message, and there is no way to post a system message into a live session — so
  the immediate turn exists on the wire as one. Instead of disguising it, it is marked: the
  prompt opens with `[[advisor]]`, the core does not echo it, and the store drops any user row
  that starts with the marker at send and on every replay. The chat reads as the advisor's rows
  and then the agent's answer. The cost, stated: the server's history holds a user message
  nobody typed, and a client that does not know the marker (the goose CLI) will show it.
- **A busy chat holds its notes instead of losing them**: `finish_turn` retries, so a review that
  lands mid-turn is answered when the turn releases. The follow-up itself is never reviewed, so
  two models cannot take turns with each other forever.
- Removed with the previous shape: `attach_advisor_notes`, `advisor::carried_notes_text` and the
  `advisor-notes` system-prompt extra.

### Removed — the mid-turn ("live") advisor

- **The advisor reviews the turn once, when it ends.** There was a second path that reviewed at
  step boundaries while the turn was still running (up to three times a turn, its own hidden
  session, repeat suppression by fingerprint). It worked and it is gone: on a real turn — one in
  this repo closed 1,637 steps — it is a second model call competing with the work it is
  watching, to say things the end-of-turn review already says about the finished turn. Cost was
  inference on every long turn; the gain was a nudge the post-turn review covers anyway.
- `schedule_live_advisor`/`live_review` (hidden.rs), `advisor::live_prompt`, the per-turn
  `live_advisor` budget/state and the `step_closed` hook are removed. Notes as
  `ItemKind::Advisor` rows, severity, read-only verification and review priorities are
  unchanged.

### Fixed — a mid-turn message no longer becomes the thing the review measures

- **The reviewed turn's ask is captured at send.** It used to be read as "the last user message
  in the transcript", so a message typed while the turn ran became the request the review
  measured the work against — and the review of the *previous* turn then complained about work
  that was never asked for.

### Changed — an advisor note is a transcript ITEM

- **The core emits each note as a row in the chat's stream** (`ItemKind::Advisor`, an ordinary
  text row whose `detail` carries the severity), through the same path a thought or a tool call
  takes. That is what makes it inline in both clients, in the order it arrived, and it is why a
  chat that is not on screen keeps its notes: they live in the core's store, not in a client-side
  list that a repaint or a chat switch could drop.
- Both clients render it as a row: a severity gutter, the advisor icon and the severity word,
  then the note — no card, no panel, no dialog, nothing pinned above the composer.
- The old client-side plumbing is gone (the app's buffered notes, the desktop's band and its
  review list). `ui.advisor` evidence moves to the row in each client, and `kind.Advisor` is a
  new ledger surface.

### Added — the advisor reads the project's review priorities

- **`GROUSE_ADVISOR_RULES`** (the chat's goose config) is read by the core and placed ABOVE the
  turn in the review prompt: operator-level priorities for every dev chat on that server. Capped
  at 2,500 characters, and absent means no section at all.
- **`.grouse/ADVISOR.md`** in the session's working directory, or any parent up to the repository
  root, is read by the advisor itself — the cwd is the *server's* filesystem, so our disk is
  never consulted and a peer chat reads the peer's rules. Notes must cite the rule they rest on,
  which is what makes a project policy checkable instead of taste. Oh My Pi's `WATCHDOG.md` does
  the same job for the same reason.
- `docs/ADVISOR.md` phase 3 is done. What is left is phase 4: mid-turn review.

### Added — the advisor may look before it speaks, and cannot act

- **Verification, not action.** The advisor is told it may check a suspicion — read, search,
  list — at most three calls, and never anything that writes, deletes, builds, tests or changes
  state; if it could not look, it says the claim is unverified. Measured first: a hidden session
  already inherits the server's tools, and a read-only `ls` ran under `smart_approve` with no
  prompt.
- **A side-channel permission request is refused at once** (`Core::permission`), and logged.
  Requests are only forwarded for a *displayed* chat, and `session/prompt` has no timeout — so
  one tool needing approval would have parked the review forever instead of failing it.
- `docs/ADVISOR.md` phase 2 is done.

### Fixed — the macOS bindings check compared a body against a header

- It has failed on every commit since 2026-11-23 with a report that looked like real signature
  drift: the normaliser stripped whitespace but not the trailing `{}` of a stub, so a protocol
  requirement never equalled its default. It now passes, and `onAdvisorReport`'s Swift default
  carries the new `[AdvisorNote]` signature.

### Added — advisor notes carry a severity, and both clients draw it

- **Every note is tagged `blocker`, `concern` or `nit`** and the card sorts by it, because the
  reader needs to know which line to act on first. The prompt demands the tag, the parser
  understands `[concern] …`, `concern: …` and a bare line, and an untagged or misspelt tag
  stays a `concern` — a typo must never demote a finding to a nit.
- **The listener payload is a list now**: `on_advisor_report(session_id, notes)` with
  `AdvisorNote { severity, text }`. Same event name and arity, different shape, so the C ABI
  version is 22 and the desktop refuses an older core instead of reading the array as text.
- **Android and the desktop both render a badge per note** in the band/card and in the reviews
  dialog: `blocker` in the error colour, `nit` muted, `concern` in the accent.
- `docs/ADVISOR.md` phase 1 is marked done. Params for phase 2 (read-only tools) and phase 4
  (mid-turn review) are unchanged.

### Added — the advisor's notes are filtered, and its parity plan is written down

- **Emission guard.** A review is delivered as its *notes*: bullets only, with acknowledgements
  (`LGTM`, `no issues found`, `nothing to add`), repeats, and anything past the sixth dropped.
  A model that has nothing to say still says something, and a card carrying an acknowledgement
  is worse than no card — it teaches the reader to dismiss the card. A review written as one
  paragraph is kept rather than discarded for its shape. Adapted from Oh My Pi's
  `emission-guard.ts`, which exists for the same reason.
- **`docs/ADVISOR.md`** now owns the advisor's rationale: what it is, what Oh My Pi's is (with
  sources), the property-by-property gap, and the phased plan — severity + delivery, read-only
  tools, per-project review priorities, and finally mid-turn review.

### Changed — the advisor is an advisor, on every turn, with only the turn in hand

- **It fires at the end of every turn in a dev chat**, tool-using or not. It used to be
  gated on the turn having at least one tool run, so a dev chat full of prose turns produced
  no review at all — which read as "the advisor is broken" rather than "nothing to review".
  Silence is the model's decision now (`nothing material`), not a gate's.
- **Its context is exactly one turn, and it is told so.** A fresh hidden session per review
  (truncated back to empty after each), carrying the user's ask, the tools the agent ran with
  their arguments and results, and — new — **what the agent told the user**. It cannot check
  "it works" against the turn if it cannot see the claim. Nothing from the rest of the chat
  reaches it, by construction, not by trimming.
- **The prompt says what it is**: the ADVISOR, not the author, with no authority and nothing
  it writes executed. The rules it is held to are adapted from Oh My Pi's advisor prompt
  (can1357/oh-my-pi, `prompts/advisor/system.md`), the same shape of feature: cite the file,
  command or line; silence by default; never restate a failure the agent already saw; never
  police scope, size or ambition; never demand backwards compatibility nobody asked for;
  never ask for style or refactors; advise only about what it did not notice.
- Tests pin the three properties that matter: the reply reaches the prompt, a turn with no
  reply says so instead of inventing one, and the instructions name the one-turn boundary
  plus the `nothing material` sentinel.

### Changed — the desktop advisor matches the phone's

- **The band above the composer is always present in a dev chat**, whatever its state — the
  newest review, or `On. It reviews each turn that did work…`, or `Off. Settings → Dev …`.
  It used to appear only once a review had landed, which made a working advisor
  indistinguishable from a broken one: the review races the reader (10–40 s) and "nothing
  material" is silent by design.
- **Reviews are per chat and accumulate** (`Manager::advisorReviews`, newest first, twenty
  kept). A send no longer retires them: `ChatController::sendPrompt` used to call
  `dismissAdvisorReport()` and delete the review the turn had just earned. Dismissing retires
  one, so the previous review becomes the band's.
- **Reviews collect in a dialog** behind the count chip, each stamped with its arrival time,
  and **tapping one — or the band's title — scrolls the transcript to the turn it advises**
  (`MessageListModel::rowForId`, resolved from the item id the turn ended on).
- Everything underneath was already shared: the core fixes (own side-channel slot, the
  `Drop` guard, the server's own error text, the no-cwd guard, the per-server
  `GROUSE_ADVISOR_*` pin) live in `libgrouse_core.so`, and no ABI changed.

### Fixed — a turn no longer deletes the reviews before it

- **Sending a message retired every review held for the chat.** It came from the original
  "a review is about the turn that is over" rule, and it meant the review you had just earned
  was deleted by the next thing you typed — measured 2026-11-30: a 166-token review on
  `mimo-v2.6-pro` arrived, and a one-word "test" turn wiped it before it was ever read.
  Reviews now accumulate (twenty per chat) and dismissing retires **one**, so the previous
  review becomes the card instead of the whole history disappearing.

### Fixed — a review waits for its own chat instead of being thrown away

- **The advisor's report lived in ONE slot and was dropped whenever the chat on screen
  wasn't the chat that was reviewed.** A review takes 10–40 s, so switching chats while it
  runs is ordinary — and a review that had just been emitted (measured: 980 chars) was
  discarded on arrival, which looked exactly like the advisor never working. Reports are now
  held per chat: the card appears when you open that chat, and it is retired by that chat's
  next turn or by dismissing it (the behaviour the field's own comment always described).
- **The app's turn log records every report it receives** (`app: advisor report <n> chars for
  <session>`), so "the core emitted nothing" and "the app dropped it" can no longer be
  confused.

### Fixed — a failed side channel says what the server said

- **Every request on the side-channel path threw its error away** (`.is_ok()`), so a review
  or a run-label pass that never reached the model could only be reported as "it did not
  work" — the reason, which the server had already sent, was dropped on the floor. The mint
  (`session/new`), the prompt and the truncate now keep the server's own error and put it in
  the turn log. Verified against this box with a raw ACP probe that runs the same three calls
  (`session/new` `_meta.hidden` → `session/prompt` → `conversation/truncate`): the server side
  answers correctly, so a failure here is the client's to explain.

### Fixed — the advisor lost its slot to the run-labeller on every turn

- **The review and the tool-run labeller shared one per-endpoint "side channel busy"
  slot, and the labeller is scheduled by the same run-end** — so when the review checked the
  slot it was already held, and the review returned without a word. A dev chat with the
  switch on therefore logged `reviewing` at the trigger and then nothing, turn after turn,
  with the model never called. Each side channel now has its own slot
  (`advisor:<endpoint>`, `labels:<endpoint>`) and its own hidden session, which is what the
  busy flag was protecting anyway: two prompts on one hidden session would cross.
- **A mint with no cwd is refused, so it is no longer attempted.** `session/new` rejects a
  cwd that is not absolute, and the empty string was the silent version of that: the mint
  failed, the purpose cooled off, and the side channel read as "never ran". It now logs
  `hidden-session <purpose>: no cwd for <session> — not minting`.

### Fixed — a panicking side channel could brick the advisor for the whole session

- **The per-endpoint "side channel busy" slot was released after the await, not on
  unwinding.** One panic inside a review therefore left the slot held for the life of the
  process, and every later review on that endpoint returned at the `if` and said nothing —
  the trigger kept logging `reviewing` while nothing ever reached the model. The release is
  now a `Drop` guard, so it happens on every exit, and a refusal says so in the turn log
  (`side channel busy (<endpoint>)`).
- **The panic log keeps the call chain, not just the location.** A location alone names the
  innermost frame, which for a panic inside a dependency is the dependency; a phone has no
  `RUST_BACKTRACE` to ask again. The hook now captures the numbered frames and appends them
  to the same line.
- The review also logs how far it got (`<n> calls to review`), so a task that dies before
  the request is distinguishable from one that died after it.

### Added — the advisor says why it declined

- A dev chat with the advisor switch on that never produces a review gave no way to tell
  why: the three gates (the global switch, the chat's dev mode, whether the turn ran any
  tool) live in two different pieces of client state, and a decline is silent by design.
  Each is now recorded in the core's turn log — `advisor <session>: dev=<bool> runs=<n>
  reviewing|skipped`, then `no hidden session` / `sent=… truncated=…` / `nothing material` /
  `<n> chars` once it starts. The log is Settings → Developer diagnostics, then long-press
  the chat title.

### Fixed — roam chats show their mode in the endpoint list too

- Selecting an endpoint's sessions (Roam tab → tap the peer, or the endpoint card's expanded
  rows) drew titles only, so a `dev` chat looked exactly like a plain one there while the
  drawer marked it with `</>`. Same readout, same place: `</>` in the accent colour for a dev
  session, the chat bubble otherwise. A readout, not a toggle — the mode is a tag written at
  creation and goose cannot change one afterwards.

### Fixed — a streaming reply no longer stops arriving, or freezes itself

- **Following now means following.** The transcript used to unlatch the follower the moment a live reply outgrew one screen, freezing that row at the text it had. For a reader who was only *watching* the reply arrive that read as truncated text: the rest existed only in state, and any scroll that settled at the bottom made it all appear at once. The auto-latch is gone; following keeps pinning to the newest text for the whole turn.
- **The freeze is armed by a finger and nothing else.** A drag still takes the row as it stands, so working through the top of a long reply does not creep under you, and grabbing again keeps the text you are on rather than re-freezing at the newest token. A reply that starts while you are scrolled away is never captured — that used to hold a *new* turn at its first chunk, which is why a reply could sit blank until a scroll.
- **A turn ending at the bottom releases the hold**, so a finished reply can never be left frozen mid-stream; a reader who scrolled away keeps the row where they left it.
- Pinned by `ChatStateTest` (`holdAt`/`releaseHold`): capture-what-is-there, keep-what-is-held, no capture for an idle chat or an empty row, and release only at the bottom. The `crossedStreamingViewport` latch and its two cases are gone with it.

## [0.3] - 2026-11-24

### Fixed — voice now stops and speaks within a single generation

- **Conversation mode has one cleanup path.** Lock, background, wire loss, permission denial, Stop and leaving the mic all run through `stopVoice`: the recorder is released, queued/spoken TTS is invalidated, the one-shot transcription request is discarded, and the bounded voice wake owner is released immediately. Starting voice now requires unlocked + foreground + microphone permission instead of failing silently inside `AudioRecord`.
- **Spoken replies can no longer outlive the turn that produced them.** The Android `Speaker` tags every utterance with a monotonic generation and ignores callbacks from an invalidated generation; Stop, barge-in, chat switch, send, lock/background and wire loss all bump it. A posted `on_speak` chunk captured before the bump is dropped instead of being spoken into another screen.
- **Dictation has one pending request.** A retake, timeout, error, Stop or wire drop supersedes the older request. The callback still carries no id — strict wire-level correlation would need a core contract change — so the residual ambiguity is recorded in [`docs/VOICE_AUDIT_2026-11-24.md`](docs/VOICE_AUDIT_2026-11-24.md). Empty transcripts and permission denials now show a visible notice while the voice UI is active.
- **Parity:** new `ui.voice-conversation` row records Android as the voice client and desktop as an explicit exclusion; the exclusion pin moves 26 → 27. No core surface, C ABI or uniffi binding changed.

### Fixed — the desktop builds and tests again on current Qt 6/KF6

- **The 2026-11-22 god-file split had left dangling state references.** `ChatController` still wrote extension/tool/peek state and the transcript index that now live on `Manager`, `TranscriptProjection` used a file-card helper left behind in the old file, `CatalogController` lost its normalized `onSessionExtensions` body, and `Manager::pushDecideRun` had no declaration. The Qt 6 headers had also removed `QJsonObject::toVariant`, `QJsonDocument::isString/string`, `QChar::isControl`, `QFileInfo::isSymlink`, `QSettings::path` and the two-argument `QByteArray::contains`; `QDBusCredentials` is now a `QVariantMap`. All of it is fixed, the `REQUIRE(...)` validation list has its missing semicolons, and the desktop build is green instead of failing with 276 compiler errors.
- **Verification:** desktop `cmake` build + `ctest` 8/8, `qmllint` with no errors, and an `xvfb-run` page-load check (clean log, killed only by the timeout). The one stale test expectation for background-task ordering was corrected to the documented newest-first grouping.

### Fixed — the committed Android .so is now byte-reproducible

- **The release gate found a real reproducibility bug.** Rust embeds absolute source paths in panic/tracing strings even in a stripped release cdylib, so the committed `.so` built in the Android image (`/home/dev/.cargo`) could never match CI's rebuild (`/home/runner/.cargo`). `scripts/build-android-libs.sh` now remaps both the cargo home and the checkout root to stable placeholders, so the committed artifacts are identical wherever the pinned toolchain runs. The regenerated libraries are staged with this release.

### Added — a voice audit record, with known limitations called out

- **Voice was audited end to end and the findings are now written down** in [`docs/VOICE_AUDIT_2026-11-24.md`](docs/VOICE_AUDIT_2026-11-24.md). The core's sentence-sized TTS stream and the dictation RPC payloads are sound on the happy path, but voice remains Android-only with known lifecycle, request-correlation, TTS-race, error-visibility, permission and parity gaps. Those are deliberately NOT fixed in 0.3; the document names the safety pass and the file references for whoever takes it next.

### Changed — chat rows now say what kind of chat they are

- **Normal chats get a chat-bubble marker.** Dev chats already carried the `</>` glyph; ordinary
  chats were visually silent. Both clients now show a bubble beside normal chats — in the main
  list, project/roam session rows, and "New chat" menu entries — so the two kinds can be told
  apart without opening them.

### Added — Goose config is editable from both clients over ACP

- **Settings now has a Goose config screen.** It lists every non-secret `config.yaml` value
  returned by goose's `_goose/unstable/config/read-all`, with search, add-by-key, edit, and
  delete. Reads, writes and deletes all go through ACP; Grouse does not open the server's files
  or environment. Secret keys can be named explicitly and are replace/delete-only — goose does
  not expose a way to enumerate them, and their masked reads are never copied into an editor.
- **The core owns the config wire contract.** `GrouseUnstable` gained `config_read_all`,
  `config_read_ex`, `config_upsert_ex` and `config_remove`; the last three carry goose's
  `isSecret` flag. Secret reads are namespaced as `secret:<key>` on the existing callback so a
  plain key and a secret of the same name cannot collide. The C ABI is version 21 with four new
  symbols, and both clients are gated to that version.

### Fixed — the desktop Settings dialog no longer collapses to a sliver

- **Settings auto-sizes again, with bounds.** QQC2 dialogs do not infer a usable width from a
  `FormLayout`; the dialog was squeezed to its Close button and every field was clipped. The form
  now reports its natural width, and the dialog uses that implicit size clamped to 90% of the
  window width, with a window-capped height and scrolling.

### Fixed — a backgrounded phone no longer lets the wire die mid-turn

- **A live turn now holds a partial wake lock.** The foreground service kept the process
  alive but not the CPU: with the screen off, Android could freeze the app long enough to
  miss a WebSocket pong or streamed tool/thinking frame. Goose treats the resulting ACP
  disconnect as the end of the prompt connection and cancels the run, which is why a
  multi-step turn stopped until another message restarted it. The app now holds a bounded,
  renewed `PARTIAL_WAKE_LOCK` from send (or live-run adoption) through run end / wire loss,
  with a short release grace for reconnect. It is released immediately on Stop, and never
  held merely for an idle "persistent connection".
- **Turn diagnostics now include the app lifecycle and wake state.** `turn.log`
  records foreground/background transitions, connection status, lost-wire events and
  wake acquire/renew/release, so the next report can distinguish a frozen process from a
  server-side cancellation without guessing.

### Changed — the background-tasks readout says what is working now

- **The lane says what it was asked to do at the START.** A delegate's tool call used to
  carry only the model's generic title ("Delegating") and a blank `detail`, because the
  core read the command argument only. It now pulls the human-readable brief from the
  call's arguments (`instructions`, `task`, `description`, `prompt`, `brief`, …), flattens
  it to one bounded line, and shows it while the sub-agent is still running — not after
  its result lands. `command` still wins for shell-like calls, and server bookkeeping
  (`source`, `subagent`, …) is never shown as a description.
- **The active count is a bubble on the mark.** The header's background-tasks glyph and
  the chat menu row now carry a small count of LIVE lanes (capped at "9+"); the desktop
  Activity section header has the same bubble. The count follows `running`, so it goes
  away when the turn is cancelled or dropped.
- **Running work is at the top, history is under a divider.** The sheet/panel now groups
  lanes on the core's `running` flag — newest first in each group — with a "Finished"
  divider and slightly dimmed rows below it. No more scrolling past finished work to find
  the agent that is still answering.

### Fixed — the full 2026-11-22 audit sweep

Twelve parallel agents audited the core, both transports, the C ABI and every client
(`docs/FULL_AUDIT_2026-11-22.md`); twelve more landed the fixes, partitioned by file
ownership. Highlights, all with regression coverage where the layer has a test suite:

- **Core reconnect never displays a chat the wire does not own.** The ended hook now advances
  the backoff regardless of whether a session was bound, and carries an explicit optional
  resume target; a displayed peer chat, a roam id or no chat at all produces `ConnectSpec::Attach`
  (no `session/load`, no `session/new`, nothing bound). A chat switch during the backoff is
  re-checked at timer time. Superseded wires' status/config/open-failure hooks are generation-
  bound, and their in-flight handshake now races shutdown, so a stale connection cannot bind,
  repaint or emit `Ready` over a newer one. Handshake and control RPCs are bounded; a second
  recipe/elicitation request errors the responder it supersedes. `connect()` no longer parks for
  15 s when superseded.
- **Paint/verify/merge ordering.** Verification now happens BEFORE the paint: when a "fresh"
  cache fails its probe, the paint is re-armed as a merge instead of leaving `merging` off and
  appending the replay tail over the cached rows (the duplicated-newest-turn bug). Cold
  `connect_resume` uses the same policy. Failed or cancelled merge loads disarm the merge gate
  and restore the painted snapshot from `ReplayGuard::Drop`. Resync no longer ends a replay mid-
  load, and a remote touch during our own turn can no longer be stamped current by `finish_turn`
  (the rows were never fetched). `sync_stamp` is per session; resync's 8s×3 follow-ups survive a
  no-move probe.
- **Turn bookkeeping on loss.** A dropped main wire and an explicit roam disconnect now release
  their turns through the shared `turn_lost` path (empty active run, run end, incomplete store)
  instead of leaving clients stuck "working". Permission answers route by `tool_call_id` to the
  owning wire — a main prompt stays answerable while a roam chat is on screen.
- **Transcript and cache round-trips** keep ToolGroup subagent steps, `seq` and the server's
  `created` stamp; the first id-less chunk adopts the next id instead of merging distinct
  messages; an identical repaint keeps the backlog cursor; a lenient load with a skipped row is
  marked unsettled; an empty save removes the stale file.
- **Roam lifecycle:** relists merge cwds instead of wiping a new chat's; emitted sessions carry
  their `dev` mode; a transient command error stays advisory so the supervisor can redial; a
  deleted open chat stops being resurrected; labels containing ':' route by longest peer prefix;
  every `session/list` page is bounded; stale permission responders die with the link.
- **Unstable shim:** `config_read` echoes the requested key and stringifies non-string values;
  new `tools_call_named` sends goose's required `extensionName` and propagates `isError` (the old
  three-arg call now fails loudly while a wire exists, silent when disconnected); malformed
  extension JSON reports an error; push dedupe is run-id aware.
- **Android:** notification inline Reply carries the session id; a deferred main open can no
  longer land over a roam chat; lost turns are removed from the client's in-flight set; turn
  release uses the actual owner; pinned MCP Apps use the right `resourcesRead` argument order;
  item ops are dropped when their owner is not the displayed chat; downloads are keyed by
  endpoint/session/path. The chart WebView now renders errors as text under a CSP with JS file
  access off and navigation blocked; entry intents are consumed only on a real launch; permission
  and elicitation sheets are hosted above the nav graph; reading position, elicitation forms and
  connection forms survive rotation; one shared fence grammar drives streaming and final Markdown;
  the project dialog scrolls.
- **Desktop:** new roam sessions use `roam:<label>:<id>`; a main-wire `Ready` no longer clears a
  peer's turn state; `grouse_load_cached_transcript` no longer overwrites the live/bind-only paint;
  AppBridge uses a 128-bit token with loopback origin and JSON content-type checks; TLS
  verification is a persisted setting (migration-safe default); wire-only connects attach;
  `grouse_tasks_paint` runs off the Qt thread. C ABI is 17 with all 102 symbols validated,
  `catch_unwind` on the push parsers, NUL-safe strings, and a use-after-free fixed in the
  core-create failure path.
- **macOS:** an advisory `Alert` no longer logs the user out; a failed open restores the previous
  transcript; the turn flag reconciles with `core.turnInFlight`; older history is reachable.
- **Ratchet and CI:** the core inventory now compile-guards 34 more client-visible record fields;
  the checker compares listener signatures, rejects escaping/anchor-comment evidence, and the
  ledger has 112 surfaces / 126 rows with 19 pinned exclusions. Android unit tests and desktop
  ctest now run in CI.

Core (counted from `#[test]` in this checkout, based on `f3585cf3` plus in-flight
edits; re-count at the revision you ship): 342 `grouse-core/src` unit tests,
4 in `grouse-roam-core/src`, 2 in `grouse-unstable/src`,
27 spine integration tests, 4 roam-core integration tests and 1 ignored live-host e2e
test; clippy `-D warnings` clean; parity self-test and checker pass; Android: 150 JVM
tests and a debug APK build.
Desktop Qt and macOS Swift builds are NOT possible on this host and remain unverified here.

### Fixed — the app comes back to the screen you left, not to the last main chat

- **A reconnect binds nothing when the screen belongs to a peer.** Reported as "when I
  leave the app and reopen it, it always opens the last non-roam chat". The client
  reconnected the main wire on a foreground return and named the **last MAIN chat** as its
  resume target even while a roam chat was on screen — and resuming BINDS, which the core
  treats as DISPLAYING (`hub.display` + `replace_rich`): the transcript on screen was
  repainted with that chat, under the roam chat's own header. The resume target is now the
  main chat on screen and nothing else; when a peer owns the screen (or no chat is open)
  the reconnect uses the new `connect_attach` — the wire, bound to nothing.
- **`Core::connect_attach` / `Connected`** (core): a connect that performs the handshake
  and binds no session — no `session/new`, no `session/load`, no display change.
  `session/list`, projects, My Day and the sign-in shim all work on it (`tasks_*` mints its
  own hidden session; nothing else needs one), and the first `open_session` binds. `ready()`
  keeps CONTRACT §4's meaning ("an open session id exists"); the new `connected()` answers
  the transport question, which is what a client needs to decide whether to reuse a live
  wire.
- **A launch attaches too**, so a cold start paints no transcript at all: the landing page
  is the startup screen, and nothing is bound behind it to be adopted later.
- **A peer's reply is no longer frozen by a main-wire reconnect.** The main wire's open
  path cleared the app's turn state unconditionally ("a new client cannot receive the old
  turn's end") — but a peer's turn was never on that wire, so every main-socket drop
  cleared the spinner and stopped the streaming row's Markdown from settling while the
  reply was still arriving. An attach now leaves the turn state alone.
- Pinned by `a_reconnect_that_binds_nothing_leaves_the_screen_alone` (the attached wire
  reaches Ready with no `session/load` and no `session/new`, the displayed transcript is
  byte-identical afterwards, `session/list` still answers, the next open binds — and, as
  the contrast that motivates it, `connect_resume` with another chat's id does replace the
  screen).

### Fixed — a chat with a reply in flight is never rebuilt from the server

Four read-only investigations plus a re-read of the code; the full findings are in
`docs/CACHE_OPEN_AUDIT.md`.

- **The premise was wrong for exactly one state.** Every open reconciles toward "the
  server's copy is a superset of ours" — but goose persists a message when it
  *finishes*, so for the whole duration of a turn the server is missing the reply
  being streamed. Opening (or reloading) a chat mid-reply therefore replayed a
  snapshot without it, and the replay's supersede/`reset` deleted the rows the store
  held *and* cleared the stream id, so the rest of the reply restarted mid-sentence.
  That is the reported "it comes back and the reply is gone / starts a paragraph in".
- **A fourth paint mode now says so**: `PaintPlan::bind_only`. A session with a turn
  in flight paints nothing, keeps its store, and takes a load with
  `_meta.replayTail: 1` whose replay is discarded — the wire is only asked to *bind*
  the session. It is never put through `verified_ask`, because the downgrade that
  exists there is a *merge*, which would anchor on the live rows and truncate them.
  Wired into `open_session_inner`, `roam::load_session` (so peer reconnects and peer
  refreshes inherit it) and `refresh_session(Full)`, which no longer deletes the
  cache or clears the store of a chat whose turn is live.
- **`incomplete` no longer sticks.** `finish_turn` returns before touching the flag
  when the turn was already released — which is precisely what `turn_lost` does — so
  a reply that arrived after a dropped turn left the chat permanently "provisional"
  and every later open replayed the whole conversation. A clean end now settles it
  either way, and a load that answers settles it while no turn is in flight, so the
  cache can be stamped and stop re-replaying.
- **The "different checkpoint every time" had its own cause**: `save_open_transcript`
  ran at the top of every peer load, including while a previous replay still had rows
  in flight, so it cached whatever prefix had arrived; the next plan then treated that
  prefix as the chat and merged behind it. It now refuses to save a store that is
  mid-replay.
- Pinned by `a_bind_only_load_keeps_the_live_rows_and_asks_for_one_message` (a store
  with a partial reply survives a load byte-identical, and the tail asked for is 1;
  the test's wire asserts no `session/info` probe is made).

### Fixed — a long reply stops being scrolled out from under the reader

- **The hold now engages when the reply outgrows the SCREEN, not when the reader drags.** The
  previous fix only fired once the reader scrolled away, which missed the case that was
  actually being reported: four lines into a long answer the reader is at the bottom, has not
  dragged anything, and the follower keeps pinning — so every token pushes the line they are
  reading off the top. The crossing of one viewport is a latch now: the follower stops
  following and the row is frozen at the text it has, so the reading position cannot move at
  all while the rest of the reply arrives in the core.
- **The jump-to-bottom button appears for a held reply even at the bottom** (it is the way
  back to the arriving text), still carrying the busy dot, and tapping it resumes following
  for the rest of that reply — the latch fires on the crossing, not on "is over one screen",
  so it does not re-freeze the moment it has been dismissed.
- A drag during a reply still freezes it exactly as before; the two triggers feed the same
  hold, and either one releases on the jump button or by settling back at the newest row.

### Changed — a streaming reply no longer drags the reader with it

- **Scrolling up to read a long reply from its start now holds still.** The newest bubble is
  anchored at the bottom of the reversed transcript, so every token it gained pushed
  everything above it up the screen — a reader on the first paragraph crept down the page at
  the speed of the model. While the reader is away from the bottom the streaming row stops
  re-rendering at the text it had when they left; nothing is lost, because the turn keeps
  arriving in the core, and the row catches up — and the list re-pins — the moment they settle
  back at the bottom. The held text lives on the screen rather than in the bubble, so scrolling
  the bubble out of view and back does not silently reanimate it mid-read.
- **A finger on the list stops following immediately**, not at the settle. A drag lasts about
  a second, and a reply that gained a line during it made the follower's own emission fire
  while `follow` was still true — snapping the reader back to the end they were leaving. The
  drag is also what arms the hold, so the bubble freezes as the reader takes over.
- **The jump-to-bottom button carries a dot while a turn is running**, so a bubble that
  stopped growing reads as "more is arriving down there" rather than as a stall.

### Changed — the Android bubble renders Markdown per paragraph while a reply streams

- **The reply up to its last blank line is parsed as Markdown, once; the paragraph still being
  written stays plain text.** That is the middle ground between the two things that were
  wrong before: re-parsing the whole growing reply per token (O(n²), and it stuttered) and
  plain text until the turn ended (nothing formatted while you read it). A block is not
  finished until a blank line closes it, so this is also the largest safe unit — and the scan
  refuses to settle inside an open fenced code block, which is the one place a blank line does
  not mean "new paragraph".
- Pinned by `StreamingMarkdownTest` (9 cases: single lines, no-break newlines, trailing blank
  lines, indented fences, paired fences, and an opening fence that is still unclosed).

### Changed — the Android context ring sits against the "…" instead of a spacer away from it

- **The 6 dp spacer between the ring and the overflow button is gone.** Both ends already
  carry margin of their own — the ring's tap target is 24 dp around a 14 dp circle, and the
  action button insets its glyph — so the spacer read as a hole in the bar rather than as
  breathing room.

### Changed — the Android chat header only marks a wire that is in trouble

- **The green dot beside the chat name is gone.** It was on screen saying "fine" on every
  glance, next to a name the user was already reading, and the healthy state is now the
  absence of a mark — the name sits alone in the middle of the bar.
- **What is left is the case that needs saying**: a slowly blinking sync mark while the
  adapter is retrying, and a steady cloud-off in the offline colour once the automatic
  attempts ran out. Both still open the instance's settings, which is where the mark was
  the only shortcut to.
- **A roam chat draws no mark here at all**: its pill two lines below already carries that
  endpoint's dot and state, so the header would have been reporting one wire twice.

### Changed — the Android chat name is centred in the header

- **The name sits in the middle of the bar, with its endpoint pill centred under it**, which
  is the shape the other assistant app gives a chat header. Both lines were left-hanging off
  the margin, so the header read as three stacked left edges (dot, name, chip) against a
  cluster pushed away on the right.
- **The centre is the title slot's, not the window's**: the background-work glyph and the
  context ring are laid out inside that slot, so when the glyph is out the name lands a few
  dp left of true centre. Drawing the name over the bar's own layout to fix that would cost
  more than the offset is worth.
- A long name still ellipsizes: the dot and the name centre as a group, and the name is
  measured against what the readouts leave rather than growing into them.

### Fixed — the endpoint pill on Android is a pill, and the header's readouts are centred

- **The roam chip lost its background somewhere between "give it a rounded shape" and
  the shipped build**: `RoamSubtitle` clipped to `RoundedCornerShape(50)` and then painted
  nothing, so the one element that is a tap target about the chat looked exactly like a
  second line of its name. It carries a background again — the quiet `surfaceVariant` tint
  when the peer is healthy, its own state colour at 16 % when it is reconnecting or down, so
  a broken endpoint reads without reading the words.
- **It is centred under the name instead of hanging off its left edge.** Left-aligned, a
  20 dp pill under a left-aligned title read as a wrapped continuation of the title. The
  chip now sits in the middle of the title column, which is where the other assistant app
  puts its remote-control badge.
- **The donut, the running-work glyph and their gaps are centred on the whole header, not
  on the first line.** The cluster was a sibling of the NAME inside the title `Column`, so
  `CenterVertically` had one line to work with and everything hung high the moment a roam
  chat grew a subtitle underneath it. The name and the pill are now one weighted column and
  the cluster is a sibling of THAT — measured against the two-line block.
- The name's `Modifier.weight(1f)` moved to that column, so a long name still ellipsizes
  into the space the cluster leaves instead of pushing the donut off the bar.

### Fixed — the attachment card no longer sizes itself from its own body

- **A `width`/`implicitWidth` cycle made `tst_qml` stall once every couple of runs.**
  `AttachmentCard` took `implicitWidth` from `body.implicitWidth + 24`, while `body` fills
  the card and the column inside it is `card.width - 28` — so an item created without a
  width read its own `implicitWidth` back as its width and grew 24px per layout pass,
  re-eliding both labels each time. The loop ran through text layout, so the runner hung
  instead of failing: **5 stalls in 10 runs** before, **0 in 20** after, with the suite's
  own test file unchanged.
- That is the cycle `FileCard`'s and `ImageCard`'s headers already warn about ("no
  implicit size derived from a child whose width derives from this card"); this card kept
  it. The natural width is now a fixed 340 like its siblings, which decides the size only
  when nothing else does — the app always supplies the bubble's width.
- **Pinned by a case, not just by the suite not hanging.**
  `test_the_natural_width_does_not_follow_the_width` creates a card with no width, gives
  it one, lets a layout pass run and compares `implicitWidth` against what it was: 340 on
  the fix, 524 on the old sizing. The wait matters — a ratchet only moves on a layout
  pass, so the first version of the case read the stale value and passed on the broken
  code.

### Fixed — the settings dialog sizes itself to the window again

- **`Window.window` does not exist on a Dialog.** `SettingsDialog` is a `Controls.Dialog`
  — a Popup, not an Item — so the attached property was always null, Qt warned
  (`QML SettingsDialog: Window.window does only support types deriving from Item`) on
  every launch, and the "80% of the window" cap silently fell through to the fixed
  `Kirigami.Units.gridUnit * 40` fallback on every screen. The height is read off the
  popup's parent item, which is the window's contentItem.
- Worth noting for log hygiene: Qt prints that diagnostic **without the word
  "warning"**, so a smoke check grepping for "warning|error" reports a clean log over it.

### Fixed — the fenced-code test speaks the paint protocol

- **`tst_manager` expected a row to be visible the instant its `Upsert` arrived.** A
  paint is `Reset` + one row per message + `Window`, and the client now buffers the
  rows until the `Window` lands them as one model reset — so the test read
  `indexForId` mid-paint and failed on `row >= 0` (reproducible, on the tree that
  introduced the batching). It now sends the `Window` every paint ends with.
- **The batching is late, not lossy**, which is worth pinning down because the rows
  it holds are the replay path: with the `Window` withheld entirely, the same case
  still passes, the safety valve landing the buffer (measured: 3186ms at the 3s
  default). The switch on the client is `if (m_painting)` — nothing outside an open
  paint is deferred at all.

### Changed — a local rebuild stops compressing a bundle it will not use

- **`flatpak build-bundle` was two thirds of a rebuild.** Measured on this tree: the
  stage that produces `grouse-desktop.flatpak` took 276s, of which **252s** was
  single-threaded compression of the app into one file, 14s the ostree export, and
  ~10s the ccache-warm sandbox build — and the next command decompressed that file
  straight back to install it. `flatpak build-export` has already written the same
  commit into `~/.cache/grouse-flatpak/repo`, which `flatpak install` reads directly.
- **`GROUSE_NO_BUNDLE=1` stops after the export.** The default is unchanged, because
  the file is what publishing hands out (`release.yml`). With the switch, a full
  rebuild of this tree is 138s instead of 375s, and the flatpak stage is 41s instead
  of 276s; installing from the local repo was verified end to end (commit installed,
  ABI 16/16/16, packaged QML identical, app alive with a clean log).

### Fixed — the core reports the ABI version its listener table actually has

- **The core said 15 while the desktop required 16.** `644376c` appended
  `on_advisor_report` — the 47th listener slot — and bumped `kExpectedAbiVersion` to 16
  on the desktop side, but left `GROUSE_ABI_VERSION` at 15 in `capi.rs`. Nothing fails
  to compile: the desktop compares the two at load and refuses a library it does not
  expect, so a bundle built from that tree simply would not start. The slot's own
  comment already read "Appended at the END; ABI 16" — only the constant was missed.
- Verified against the shipped artifact, not the source tree: the installed
  `libgrouse_core.so` answers 16 through `grouse_abi_version()`.

### Fixed — visiting Roam no longer flattens the sidebar's projects

- **Opening a roam chat made the WHOLE local session list render as one peer group.**
  `m_activePeerLabel` means "the peer whose CHAT is open", but `coreOnSessions` stamped
  every row of the local `session/list` with it, and a row's sidebar section is derived
  from that stamp — so after a roam chat every local session landed in
  `peer: <label>`: the Projects band gone, the list flat, nothing under it grouped.
  The peer label belongs to the peer's own list (`coreOnRoamSessions`), which is where
  it is now set; the local list never carries one.
- **Switching back to Main re-lists**, so rows already stamped by an older build (or by
  a list fetched while the peer was open) are repaired on the click instead of waiting
  for the next refresh. One round trip, and only when a peer chat was actually open.
- Regression test: `tst_manager` opens a roam session, feeds a local list with one filed
  and one unfiled chat, and asserts the sections are `projects` / `proj:<id>` / `chats`
  with no `peer:` anywhere. It fails on the previous code with exactly the reported
  symptom (`peer:Phaethon|peer:Phaethon|peer:Phaethon`).

### Fixed — a load no longer redraws a transcript that did not change

- **A merge repaint is now skipped when the window is already what is on screen.** The core
  ends a successful merge with a Reset + the whole window — deliberately, because a client
  that appended the replayed tail still holds a stale suffix the anchor dropped store-side.
  But when the replay re-supplies exactly the rows the client already has (a chat that has
  not moved since it was opened), the Reset rebuilds every delegate and re-pins the view to
  show the same thing. `flushPaint` now compares the incoming window with the model's rows
  and, when they match, leaves the model — delegates, content height and scroll position —
  untouched, logging `paint skipped: N rows, the window already matches`.
- The comparison is on identity and size (id, text, output, status, title, tool calls), not
  the whole row: `seq` is re-stamped by a wholesale paint and means nothing to the view.

### Fixed — the chat no longer freezes for a second after it opens

- **The scroll-to-end loop was doing the freezing.** `pinToEnd` ran a bounded **forty-pass**
  loop of `positionViewAtEnd()`, and that call forces a full layout of the whole window
  — so a 60-row transcript was laid out several times back to back. Measured on a roam
  open: five consecutive main-thread stalls of 0.4–1 s *after* the transcript had painted,
  plus 1.9 s on the next open. It is now a single `positionViewAtEnd()`; convergence comes
  from `onContentHeightChanged`, which already fires as lazily measured rows settle.
- **A stall detector** logs any main-thread gap over 250 ms together with the chat on
  screen (`main thread stalled Nms (<session>)`), because "it locks" and "it is briefly
  empty" look identical from the outside and want opposite fixes.
- **The QML side can mark its own phases** (`Mgr.timingMark`), so `switch -> <session>`
  and `opened <session> at the end` land in the same file as the open timings.

### Changed — a repaint lands in one piece, not blank-then-rebuild

- **A transcript paint is applied atomically.** The core sends `Reset` + one row
  per message + `Window`, and the client cleared the model on the `Reset` and then
  appended row by row — so a reopen that merged a tail went blank, grew back, and
  then jumped a third time when the merge's end-of-replay repaint landed. The rows
  are now buffered between `Reset` and `Window` and swapped in with ONE model reset:
  cached rows stay on screen, the delta arrives, and the reconciled window replaces
  them in a single step. A 3s safety valve lands the buffer if a load dies mid-paint
  and never sends its `Window`.

### Changed — opening a chat no longer blocks the UI thread

- **A chat switch, and `New chat`, now run the core's blocking work on a worker.**
  Opening a chat reads and parses its cached transcript, and for a thread chat (which
  `session/list` never returns) it also asks the server for the session's cwd;
  creating one is a handshake. All of that ran on the UI thread, so the window froze
  from the click until the new chat appeared. It now runs on one background thread, in
  click order — one thread, not a pool, because the last paint is the one that must
  stay. The window still answers the click immediately: the model clears and the
  status line changes before the task is queued, and every event the core emits is
  marshalled back onto the main thread exactly as before. This is the shape the
  Android client has always used (`ConnectionManager.io {}`).
- The per-switch timing line now reports both halves:
  `grouse: open <id> painted in Nms (R rows; worker Mms: open X, cache Y)`.

### Changed — a reopen lands on what is new, and the cache costs one parse

- **A chat reopened with something new in it now opens at the NEWEST message.** Every
  reopen used to restore a remembered reading position (distance from the end), so a
  thread that had received a note while it was closed — the briefing writing into an
  area — opened above that note. The page now keeps the session's last-activity stamp
  from when you left and compares it against the server's current one: unchanged means
  restore, changed means land at the end. A thread chat is never in `session/list`
  (it lives in the assistant project, which the core filters out), so it has no stamp
  to compare and always lands at the newest row — which is what a thread wants.
- **A chat whose rows arrive AFTER the switch no longer opens at the top.** The
  scroll-to-end loop gave up on an empty transcript — it "settled" at height 0 and
  cleared the one flag that asks for the bottom — so the cache read and the replayed
  window then landed with nothing left asking for the end. The flag now stays armed
  until there are rows to be at the end of, and an empty list no longer starts the
  loop at all (it was 40 layout passes on nothing).
- **The transcript cache is parsed once, straight into its types.** `load_transcript`
  built a `serde_json::Value` tree and then deep-cloned every item out of it to
  deserialize, so a conversation was copied twice before a single row was painted —
  and this runs on the UI thread on every chat switch. The write side borrowed the
  slice instead of building a `Value` first. A file the typed parse rejects still
  falls back to the old lenient read (skipping an unparseable row rather than
  discarding the conversation).
- **One timing line per chat switch**, so "the client hangs on a switch" stops being a
  guess: `grouse: open <id> painted in Nms (R rows, sync Mms)` splits the synchronous
  cost (cache read + parse, and any core probe) from the wait for a painted window.

### Fixed — the composer's Send button no longer squashes

- Preferred width is not a floor in a Qt layout, so a narrow chat pane shrank the
  buttons and clipped their labels ("Se"). The mode pill, attach and Send/Stop now pin
  `Layout.minimumWidth` to their own implicit width, and the entry field's floor drops
  to three grid units — the field is the only item that can shrink. MyDay's assistant
  row gets the same pin.

> **Release-note cut-off.** The bare `grouse 0.2.x (versionCode N).` lines in this file
> were trailers: each named the version the section ABOVE it shipped in. The five most
> recent are promoted to the dated headings below; older ones are kept verbatim in the
> archive section. Per-release notes resume at 0.3; the 0.2.119–0.2.x gap is
> recorded in git history, not in this file.

## [0.2.118] - 2026-11-19

### Changed — the chat's own menu, and background work gets the mark it deserves

- **A "…" in the top-right corner, where the other app keeps its overflow.** It opens the
  chat's sheet: Background tasks at the head, then the session actions (Rename / Move to
  project / Export / Archive / Delete) that until now were reachable only by long-pressing
  this chat's row in the drawer. The drawer keeps its long-press; this is the same sheet,
  pointed at the chat you are actually reading.
- **Background tasks has a mark of its own: a diamond outline with a solid core.** Drawn
  rather than borrowed from Material, because it has to be the same mark everywhere it
  appears — the app-bar glyph, the menu row, and the composer's "+" tile now all use it, and
  the feature is named "Background tasks" in all three. It replaces the "3 running" pill,
  which said the same thing in words and stayed for the life of a chat.
- **The glyph sits left of the context donut and only while work is live.** Tapping it opens
  the same sheet. When nothing is running it is not there, so the header has one fewer thing
  to read in the ordinary case.
- **A roam chat names its endpoint UNDER the chat's name**, the way the other app puts
  "Remote Control" there, instead of as an AssistChip on the far right. The chip competed
  with the donut for the one line and reported the wire's state a second time right beside
  the connection dot; the subtitle keeps its colour (grey when connected, amber while
  retrying, red when down) and still opens the endpoint's page.
- The Assistant thread's "…" menu carries Background tasks only — notify and the scheduler
  find that session by id and by the exact title "Assistant", so rename/archive/delete are
  deliberately absent there.

## [0.2.117] - 2026-11-19

### Fixed — a roam reopen that came back showing an older turn

- **A stale-cache open merges in place instead of re-downloading the chat.** A merge keeps
  the cached prefix and replaces the tail, anchored on the first replayed row the cache can
  name — and that used to be identity only. goose's replay tail is turn-aligned, so the first
  replayed row is very often a USER prompt, and goose sends no user chunk for a prompt a
  client wrote: the cache holds that row under the core's own `@n` key, never the server's
  message id. The anchor matched nothing, the merge reported a gap, and a gap is answered
  with a whole-session replay — the loading bar on an open whose transcript was already on
  screen. The prompt-adoption path (a replayed prompt matched to the echo it already has) is
  now an anchor too.
- **A reopen can no longer come back with LESS than it found.** The gap's rebuild clears the
  store before replaying the whole session, and that rebuild is capped at two minutes and can
  die with a roam link mid-stream. When it did, the release painted whatever prefix had
  arrived: the newest turn gone, an older one at the bottom, and nothing reported. The rows
  the client was reading are now kept and restored, and the session is marked incomplete, so
  a transcript with a hole in it can never be saved as a current cache.
- **The loading bar belongs to the whole load.** It ended before a merge's rebuild had even
  started, so the screen changed after "loading" was over. And a suppressed load — a fresh
  cache, whose replayed rows are thrown away — no longer announces `0 of N` at all, which is
  what made a fully cached open flash the bar for a replay that never painted a row.

## [0.2.116] - 2026-11-18

### Changed — the long-press chat menu is a sheet, not a dialog full of buttons

- **One row per action, with an icon.** The sheet carries the chat's name (and which endpoint
  it lives on), then Rename / Move to project / Export / Archive / Delete as tappable rows
  with 12dp of vertical padding — where the dialog stacked six 48dp platform buttons inside
  its own 24dp margins, so a four-action menu took most of the screen to say four short words.
- **The ellipses are gone.** "Rename…", "Archive…", "Delete…" promised a second dialog on the
  same row that already opens one; the row is the promise.
- **Delete sits apart, below a rule**, in the error colour — a thumb reaching for Archive one
  row up should not be able to land on it. There is no Cancel row: a sheet dismisses with a
  swipe or a tap outside, which is the gesture the rest of the app already uses.
- The sub-dialogs (rename, archive, delete) are unchanged: they are confirmations, and a
  confirmation is the right thing for a dialog to be.

## [0.2.115] - 2026-11-18

### Changed — the Activity slide-out is withdrawn, and the app bar gets out of the way

- **Activity is a bottom sheet again**, opened from the composer's "+" sheet and from the
  header count while work is live. 0.2.114 gave it a permanent tab on the chat's right edge,
  which answered "too buried" by putting a new control where there is no settled home for one —
  where the button belongs is still an open question, so the surface goes back to where it was
  rather than shipping a guess. The blurb stays gone and the empty state is one line either
  way.
- **The context donut sits halfway back towards the roam endpoint chip.** 0.2.114 opened the
  gap on the correct side but overdid it; it is 6dp now instead of 12dp.
- **The app bar no longer appends " · working…" to the chat's name.** The title is the one
  piece of text that says where you are, and it was being rewritten in exactly the moment you
  are most likely to be reading it. The composer's thinking line already reports the turn, and
  the running count still appears beside the donut.

## [0.2.114] - 2026-11-18

### Changed — Activity is a pane on the chat's right edge, and the app bar is quieter

- **Activity is no longer behind the composer's "+" sheet.** It is a right-edge tab on the
  chat (an icon plus a live count) that slides out as a pane, the same shape as the
  pinned-app dock — so a delegate can be watched while the turn keeps writing, which a sheet
  that dismisses on the first scroll could not do. The tab is there whenever the chat HAS
  lanes, not only while one is live: the old header pill appeared with the work and vanished
  with it, which is why the surface was only findable in the + menu. It stacks above a pinned
  app's tab when both exist, shows the running count in amber, and falls back to the total
  when nothing is running. Back closes it; the + sheet still lists it, so a chat with no lanes
  yet can still see that the surface exists.
- **The blurb is gone.** The old sheet opened with two paragraphs explaining what a lane is,
  above an empty state that explained it again. The pane is a title and the lanes; a chat with
  nothing to show says so in one line.
- **The context donut finally has room off the roam endpoint's name.** The gap had been added
  BEFORE the ring, where it did nothing: the weight spacer pushes the cluster right, so extra
  width there only moved the ring's left edge and never opened space on its right. It is after
  the ring now (12dp), and the ring sits in a 24dp tap target instead of being a 14dp one.

### Fixed — the context breakdown after a compaction

- **The breakdown no longer shows the pre-compaction window.** The donut dropped to the new
  usage (it reads the provider's own `usage_update`) while the panel underneath went on saying
  "429k / 1.0M": the breakdown is a measurement of the next request, cached so that reopening
  it is instant, and a compaction rewrites the conversation that measurement described.
  Compaction completion now drops the cached report and, when the panel is showing,
  re-measures — the numbers on screen are the ones that are lying, and a spinner is honest.
  Both completion paths count (the server's "Compaction complete" line, and a run ending while
  a compaction was armed), and whichever sees it first is the one that spends the tokenization.

## Archived shipped releases (0.2.112 and earlier)

> **Cut-off.** Everything above this line in `Unreleased` and in the dated
> sections is current or recently shipped history. Below, the original trailer
> lines (`grouse 0.2.x (versionCode N).`) are kept verbatim as the historical
> record: each marks the version the section ABOVE it shipped in. These are
> shipped releases, not unreleased work. This file has no per-release notes for
> 0.2.113, or for 0.2.119–0.2.131 (the build file at `f3585cf3`); those are in
> git history. Dates for the older markers can be recovered from the version
> bumps in `clients/android/app/build.gradle.kts`.

### Added — the advisor's model is an operator env var

- **`GROUSE_ADVISOR_MODEL`** (and, when you need it, **`GROUSE_ADVISOR_PROVIDER`**) set in the
  GOOSE SERVER's environment chooses the model the advisor reviews with. Unset, nothing
  changes: the review runs on whatever provider and model a new session gets by default.
- **Set once, both clients agree.** The core reads the value from the server itself
  (`_goose/unstable/config/read`), which consults the server process environment before its
  `config.yaml` — so there is nothing in either app to configure and nothing to keep in
  sync. That is the whole reason it is an env var rather than a picker: a per-app setting is
  a per-app drift, and the phone cannot be handed an environment.
- **Provider first, then model.** The pin is applied to the hidden session the review runs
  on, in that order, because a model name is resolved against the session's current
  provider's catalog — pinning the model first can be refused or resolve to the wrong thing.
  A single-provider box only needs the model.
- **A refused pin is loud**, unlike a refused review: an env var naming a model the provider
  does not serve would otherwise make the advisor silently stop working, and the cool-off
  would then hide even the retries. The core prints `advisor model pin refused (…)` with the
  server's own error.
- config.yaml works too, with the key spelled `GROUSE_ADVISOR_MODEL` — the file lookup is
  verbatim while the environment lookup is case-insensitive, so the uppercase spelling is the
  one that works in both places.

### Removed — plan mode

- **Plan mode is gone from both clients and the core.** It was a toggle, a popup, a
  `[plan-ready]` sentinel and a system-prompt extra — and it could not be trusted. goose has
  no read path for a prompt extra, so each client mirrored the flag locally: turn it off on
  the phone and the desktop still believed it was on; a fresh device showed off while the
  server kept appending the plan instruction. The model itself said it best — asked whether
  it was still planning, it answered that nothing in its context told it a mode, which is
  exactly the problem. It also leaked: replies began explaining the `[plan-ready]` handshake
  to the reader.
- Writing "plan it first, don't edit anything until I say" is a sentence, not a mode, and it
  needs none of that machinery. The advisor (above) covers the durable half — a review after
  the fact — without any session state to drift.
- **The composer row is fixed with it.** The Plan chip in the phone's input row had pushed
  the SEND button half off the screen (the row had no way to shrink: every child was
  fixed-width and the last one got clipped). The model pill now takes the slack and
  ellipsises when there is none, so a control added to that row can no longer hide Send.
- Kept: the dev mode itself — the `grouse.mode` tag, the `</>` marker, the chat/dev choice at
  creation, the Dev settings section and the advisor. grouse#5 survives without plan mode:
  the dev tag still cannot be mutated, so `session/meta/update` is still wanted.

### Added — an advisor on every dev turn

- **A second opinion after the turn, on both clients.** Settings → Dev has a new switch
  ("Review each dev turn with an advisor"). When it is on, every turn in a dev chat is
  reviewed afterwards by a second model call and a short note appears above the composer —
  defects first, then missed cases, then risks, then work the turn left unfinished. If the
  work looks right the model answers "nothing material" and NOTHING is shown, so a quiet
  turn stays quiet.
- **The review is not part of the conversation.** It is deliberately outside the transcript:
  shown beside the turn, dropped when the next turn starts or the chat changes, and never
  sent back to the model. A review replayed as history would have the advisor reviewing
  itself, and it would grow the context of every later turn.
- **GLOBAL, not per chat.** "My dev chats get a second opinion" is how you work, not a
  property of one conversation — one switch, both clients. Off by default: each review is a
  real inference.
- **It runs on a hidden session**, the same path the tool-run summarizer uses: `_meta.hidden`
  so it never appears in a session list, one ordinary model call, then
  `session/conversation/truncate` back to empty so it cannot accumulate a conversation. It is
  a prompt and a model call, not a delegate, a recipe or a goose change.
- **What it sees** is the turn as it happened: the request, then each tool call with its
  arguments and (clipped) result — the edits, the shell commands, the test runs. Caps keep a
  single huge `write` from turning the request into a copy of the file.
- **Its failures are silent.** A review is a courtesy; a broken one must never surface as an
  error in a chat that did nothing wrong, and a cool-off keeps a failing path from costing a
  hidden session per turn.

grouse 0.2.111 (versionCode 215).

### Added — dev mode on the phone, and plan mode with it

- **A dev chat is created, not converted.** The drawer's "New chat" row is a choice now
  (chat / dev chat) and the landing page offers the dev variant beside "New chat"; on a roam
  peer the same choice rides `session/new` on THAT peer. A mode is a `grouse.mode` tag written
  at creation and our goose has no mutation for tags, so creation is the only moment it can be
  chosen — which is why it is nowhere else.
- **`</>` marks a dev session** in the drawer (free chats and project chats alike), from the
  mode the core derives for every row.
- **Plan mode**: a "Plan" chip in the composer, on dev chats only, that writes
  `_goose/unstable/session/system-prompt/set` (key `plan`) and keeps a local mirror, exactly
  like the desktop. A finished plan opens a sheet with Approve / Approve and compact / Edit
  plan / Cancel; approving turns plan mode off, the other two leave it on so the chat can keep
  iterating.
- **The popup waits for the model, not for a turn.** It opens when the reply carries
  `[plan-ready]` on its own line — `GrouseUnstable.plan_ready`, the same predicate the desktop
  uses, now exported through uniffi as well as the C ABI — so a plan-mode turn that ends with a
  clarifying question leaves the chat alone. The sentinel is stripped from the transcript and
  from the sheet: it is a handshake, not content.
- **Settings has a Dev section**, empty on purpose, like the desktop's.

grouse 0.2.110 (versionCode 214).

### Fixed — the desktop could only say no

- **Tool approval offers the server's own answers again.** The dialog listed the request's
  options with a `Repeater` bound to `Mgr.permissionOptions()` — an invokable, so QML evaluated
  it once, when the dialog was constructed at start-up, while nothing was pending. The list
  stayed empty for the life of the process and the only button left was the static "Deny": every
  approval on the desktop was really a denial. The options are now a property, assigned when the
  request arrives, and the buttons are labelled from the option's *kind* ("Allow once",
  "Always allow", …) instead of its id (`allow_once`).
- **An allow answer carries an option id.** The delegate read `modelData.optionId`, but the
  core's record is snake_case (`option_id`) like every other one, so a populated button would
  have answered with `undefined` — i.e. a denial again. The id is also cleared before closing,
  so `onClosed` (which denies) cannot answer the same request twice.
- **The desktop did not link at all.** `flushAfterCompaction()` was declared inside
  `signals:`, so moc emitted a definition beside the one in `manager.cpp` and the link failed
  with `multiple definition`. It is a method ("Approve and compact" defers the go-ahead until
  the compaction clears), not a signal; it moved out of the signal block.

### Added — dev sessions on a peer, and a marker that is right in both drawers

- **The `</>` marker was in the wrong drawer.** It sat in the Roam list's delegate, where the
  model had no `dev` role — an undefined reference per row, so it could never paint — while the
  main session list, which is where local dev chats appear, had no marker at all. Both lists
  render it now, and both models resolve the role (`SessionListModel::DevRole`,
  `RoamListModel::DevRole`).
- **A roam peer's sessions carry their mode.** A mode is a `grouse.mode` tag: written at
  `session/new`, filtered on, never returned with a row. A peer's rows were therefore all
  "unknown", so the marker had nothing to read. The core now walks the known non-default values
  over each peer's `session/list` on connect and on relist (one filtered request per value, best
  effort — a failed walk just leaves the rows reading as chats) and stamps the effective mode on
  every row. A chat this client creates but that has no messages yet is invisible to both the
  peer's list and the walk, so its mode is remembered locally until the server's own row appears.
- **New chats in a mode, on a peer too.** The peer row's "New Chat" is a menu now (chat / new
  dev chat / a directory of your choosing), and the directory dialog gained a "Dev session"
  box — a mode is fixed at creation, so the choice has to be made there, exactly like the local
  sidebar's New Chat. The long-press gesture it replaces is preserved as a menu item.
- **Settings has a Dev section.** Empty on purpose: dev-only behaviour (plan mode, the code
  advisor, a changes panel) is per-chat today, and their settings belong there rather than in
  the chat.

grouse 0.2.109 (versionCode 213).

### Added — every push arrival is recorded, shown or not

- **"Push is broken" is now answerable from the phone.** The sender only ever learns that the
  UnifiedPush server *accepted* the POST (uppush answers `201 {"success":true}` for a token it
  knows, `404` for one it does not), so from the console "it never reached the device" and "it
  arrived and the policy suppressed it" are indistinguishable. `GoosePushService.onMessage` now
  writes `push <kind> shown=<bool> <summary>` into the same in-app turn log as the turn
  machinery (long-press a chat title), before the show/hide decision acts on it. No behaviour
  change; `decideNotify` still owns the decision.

### Fixed — a roam chat showed another chat's context breakdown

- **The report is now keyed to its chat.** It is one value, so a chat whose measurement had not
  arrived painted whatever the previous chat answered — a large roam session showing a small
  local one's numbers under its own donut. `contextReportSession` travels with the value and the
  panel refuses a report that is not for the session on screen; opening a report for a different
  chat clears first rather than showing a slightly-wrong number.
- **The wait now says it landed.** Measuring a 600k-token chat takes seconds and previously
  changed nothing on screen, which reads as a missed tap: there is now a "measuring this
  context" line while the first answer is in flight.
- **The report's RPC timeout is 120s, not 30.** It tokenizes every message in the conversation,
  and over roam the peer does that on the other machine; 30s cut it off exactly where it was
  most useful.
- **A failure is logged instead of swallowed** (`grouse-core: context report for <id> failed:
  …`), so a peer that never answers is distinguishable from one that has no such method.

grouse 0.2.98 (versionCode 200).

### Fixed — the context breakdown grouped, and it no longer makes you wait for it

- **Grouped by category, collapsed until tapped.** goose's `category` is the CLASS
  (`tool_definitions`, `additional_instructions`, …) and its `label` is the THING (a tool, a
  hint file, an extension) — so the first version printed "Hints and project instructions"
  forty times while the informative string sat in a field it never showed, on a list long
  enough to fill the screen. One row per category now carries the total and a bar, its
  segments nest underneath, and only a category with more than one segment gets a chevron.
- **The previous answer stays on screen while a new one is measured.** The server tokenizes
  every message in the conversation, so a 600k-token chat takes seconds; blanking the panel to
  re-measure the same thing made a slow answer look like a broken tap. The last report is
  cached per session (re-opening the panel is instant), the header says `measuring…` while a
  refresh is in flight, and tapping the total forces one.
- A server that never answers stops saying `measuring…` after 8s rather than spinning forever.

grouse 0.2.97 (versionCode 199).


### Changed — a chat's project is now written as a client tag as well as goose's column

- **`session/new` carries `_meta.tags {"grouse.project": <slug>}` beside `_meta.projectId`**, and
  a listed session's project is read column-first with the tag as fallback. goose is moving
  project association out of the server (grouse#5; upstream #13014 asked for exactly this, and
  #13173 shipped the first half — client-owned tags, indexed and filterable), so the aim is that
  the day `project_id` disappears, nothing in the clients has to change.
- **Nothing changes on an older server.** `_meta` is a per-key allow-list on goose ≤1.58, so an
  unknown `tags` key is dropped; the column still files the chat. On 1.59+ the tag is persisted
  and `session/list` can filter by it.
- **The read side prefers the column while it exists**, because `project_id` is not only
  organisational: it is the key goose uses to inject a project's instructions, which is what
  makes the assistant persona apply in a thread chat. A tag cannot do that, so a tag-only world
  still needs an answer for instructions.
- Namespaced on purpose (`grouse.`), per the ownership rule #13014 asks goose to enforce, so a
  future goose key or another client's `project` cannot collide with ours.
- One consequence worth knowing: `session/list` returns only sessions **with messages**, so a
  freshly created chat is invisible to a tag filter until its first message — the same rule that
  makes a just-created chat invisible to any list.

### Added — tapping the donut shows what fills the window

- **The context ring is now a button.** Tapping it opens the server's own breakdown of the
  next request (`_goose/unstable/context/report`, goose ≥1.58 — we now run 1.59.0): system
  prompt, each extension's instructions, hints and project instructions, tool definitions per
  extension, turn context, the compaction summary, and the conversation by message kind, each
  with its token count and a proportional bar, in request order.
- **It is a different number from the ring, on purpose.** goose tokenizes the request it
  *would* send; the ring shows the provider's billed count for the request it *did* send. Both
  are labelled so the difference reads as two measurements rather than a bug.
- **Android** renders it inline under the title row (no second modal); **desktop** opens a
  modeless dialog from the footer's context label, so it can stay open while you type.
- **A server without the method answers nothing at all** — the call is quiet by design, so an
  older server shows the numbers it always did instead of an error about a feature it lacks.
- Carries **ABI 13**: the listener table gained `on_context_report`, which the desktop
  requires on the next rebuild.
- Also in this release: the project tag write (`_meta.tags`), below.

grouse 0.2.96 (versionCode 198).

### Fixed — a roam dial that hangs now says so

- **The iroh dial is bounded (30s).** `roam_connect` awaited relay discovery and the QUIC
  handshake with no timeout. An unreachable relay parked that future forever, so the core's
  supervised retry never finished an attempt and never emitted its terminal error: the app
  sat on `connecting: reconnect N` and the user got "cannot connect" with no error at all.
  A stalled attempt now fails after 30s, the 6-try budget reaches "giving up after 6
  reconnect attempts" in ~90s, and the app's own redial takes over from a real status.
- **Android**: the endpoint card names the phase under its header (`dialing`,
  `reconnect 3`, `no reply`) instead of showing only a coloured dot, and the chat's roam
  chip becomes `laptop · no reply` while that peer is not ready. The full explanation
  stays on the endpoint page.
- **A terminal error is no longer overwritten one second later.** The app used to
  re-dial a peer that had just exhausted the core's six attempts, which replaced
  `error: …` with `connecting` before it could be read — the error "flashed" and the
  screen went back to an endless-looking retry. The app's roam retry loop is gone: a
  failure now stays on the card with its explanation and a **Retry** button, opening
  the Roam screen no longer re-dials a failed peer, and a foreground return gives one
  fresh attempt per fallen peer.

grouse 0.2.95 (versionCode 197).

### Fixed — "26 running" on an idle chat, and an Activity pill that read as part of the host name

- **`in_progress` is not the same as running.** A tool call whose response never came — a
  stopped turn, a dropped wire — keeps `in_progress` in the stored history for good; this
  session has **27** of them, which is exactly what the badge was counting. `ActiveWork`
  gains **`running`** = `status == "in_progress"` **and** the chat holds a turn. Without a
  live turn an open call is reported as a lane only if it has sub-agent steps, and clients
  render it "unfinished", never "running".
- **Android**: the activity control moved out of the action slot — the roam chip was cutting
  its badge off — into the title row, immediately **left of the context donut**. It is no
  longer a wrench (that means tools): a small pill reading "N running", shown only while
  something is genuinely running. The composer's + sheet keeps the permanent Activity entry.
- **Desktop**: the panel's row badge follows the same `running` rule ("unfinished" is its own
  state), so the Activity tab cannot claim a stale call is in flight.

grouse 0.2.92 (versionCode 194).
### Added — the chat's work lanes (sub-agents and background work), both clients

- **`Core::activity()`** (`CONTRACT` §3.7): the active chat's lanes — every tool call that
  reported a **sub-agent** step, plus everything still `in_progress`. goose keeps sub-agent
  sessions out of ACP, so the parent's delegate row is the only record of what a delegate
  actually did; the core exposes it as `id`, `title`, `detail`, `status`, `subagent` and
  `steps`. It is a getter over the transcript the core already holds (no network, no extra
  state), so it works on a roam chat, a replayed chat and a cached one alike.
- **Desktop**: the per-chat panel is now DOCKED, not an overlay. The `Kirigami.OverlayDrawer`
  that floated over the conversation is replaced by a `SplitView` pane (`ChatSidePanel.qml`,
  draggable divider), so it can stay out while you read — and it carries two tabs: **Tools**
  (what it always had) and **Activity** (the lanes above, with each sub-agent's child tool
  calls listed). The Tools pill toggles the pane.
- **Android**: a header badge shows the live lane count while the chat is working and opens an
  Activity sheet (`ActivitySheet`) with the same lanes — the delegate's brief, its status and
  the sub-agent's own calls. Nothing appears in a quiet chat.
- Refreshed from the tool rows that carry step/status changes (`on_item`), on `on_run_ended`,
  and when the panel/sheet is shown; a no-op refresh does not repaint.

### Fixed — the Android Activity surface is reachable

- The header badge only appears while the chat HAS lanes, so it was invisible in exactly
  the chat you want to inspect after the fact. The composer's **+** sheet now carries an
  **Activity** row permanently (with the live count), alongside the tools list; the header
  badge stays as the at-a-glance version.
- A chat now learns its lanes when it is painted (`TranscriptOp.Window`), not only from a
  tool row — a delegate that finished before the chat was opened has no live row to nudge
  the refresh, so the badge could stay empty on entry.

grouse 0.2.91 (versionCode 193).
### Fixed — a project's older chats came back (session/list pages were never followed)

- **`session/list` answers 50 rows at a time, ordered by last message, with a `nextCursor` —
  and the core sent one request and stopped.** This box's Assistant thread chats and hourly
  scheduled runs fill that first page on their own, so every older chat fell off the end of
  what the clients were given: the Media project drew "Games" alone where it used to draw
  Movies, Music and the rest. Measured against the live server: page 1 = 50 rows with a
  cursor, page 2 = "Movies", "Music" and three media sessions.
- The core now walks `nextCursor` to the end (bounded at 40 pages), de-duplicates by id and
  emits the union as one `on_sessions` — and the same for every roam peer's list. A failed
  FIRST page still stays "no answer" (nothing painted) instead of an empty drawer that reads
  like every chat was deleted; a later page that fails keeps what was already collected.
- `tests/spine.rs` pins it: the fake server hands out a two-page list, and the test asserts
  both pages arrive AND that the second request carried `cursor`.

grouse 0.2.89 (versionCode 191).
### Changed — a launch opens nothing

- **No conversation loads by itself any more.** A launch used to land on the Assistant thread
  (immediately, or — when its id was not cached — as soon as a `session/list` arrived, which is
  what opened a chat a minute in on whatever screen you had walked to), and a relaunch could
  drop you back into the restored chat route. Now: the app connects, shows its landing page, and
  stays there until you pick something. The nav stack is reset to the landing page on launch, so
  a process death no longer reopens the chat you were in.
- **The wire still resumes the last main chat.** That is not an open — nothing adopts it, so
  `currentSession` stays empty — it just avoids minting a throwaway `session/new` (an empty
  "New Chat") on every launch. Tapping a chat adopts it as usual.
- Tapping Assistant before the session list has arrived still parks the open, and it is still
  dropped if you walk off to My Day or a project before it lands.
- The launch Ready still fetches the session list (that is what the landing page's recent chats
  come from): skipping the adoption must not skip the one fetch that made the page useful.
- Desktop parity: `autoConnect()` no longer leaves the landing page (`connectToServer()` clears
  it for the manual Connect path; a launch re-asserts it), so both clients open on their landing
  view with nothing loaded.

grouse 0.2.88 (versionCode 190).

### Fixed — the launch's Assistant landing can no longer open a chat later, elsewhere

- Opening the app is meant to land on the Assistant thread. When its session id is not cached
  yet the open is DEFERRED until a `session/list` arrives — and that list can land long after the
  app is usable, on whatever screen the reader is on by then, so a conversation appeared to open
  by itself while clicking around. The deferral is now bounded to the launch (15 s) and to the
  chat surface: going to My Day, a project, a roam endpoint or settings, or opening a session or
  a new chat, drops it. A landing the reader ASKED for by tapping Assistant still survives the
  drawer it was tapped in, and is dropped only if they then go somewhere else. Drops are written
  to the turn log ("dropped the deferred Assistant landing").

### Changed — My Day opens on its cache and refreshes behind it

- **The tab used to force a reload before it displayed anything.** One refresh is four tool
  calls plus a thread-map read, so an open was a spinner until all of them answered, and with no
  wire (cold start, offline) the lists never filled at all. The core now writes the last
  **complete** board to `<cache>/my-day.json` and replays it on open, marked `"cached": true`,
  while the refresh runs behind it — a paint is a disk read and one callback
  (`tasks_paint()`, C ABI `grouse_tasks_paint`). Both clients call it on open before asking the
  server; a cached paint keeps the refresh affordance turning, because it is the live envelope,
  never the cache, that ends it. Only an envelope whose three sections all answered is written —
  a partial refresh would replay "nothing is open" as if the server had said so.

### Fixed — a failing hidden session can no longer mint an agent per retry

- The core's three hidden-session users (the My Day host, the per-endpoint file-fetch host, the
  step-label summarizer) all drop their cached session on any failure — right for recovery,
  wrong as a retry policy, because each retry creates a **whole goose agent**: extensions leased,
  MCP servers spawned. Measured on the roam agent 2026-11-06: ~500 hidden sessions a day and 75
  `attachments-mcp` children after a burst. A failure now cools that purpose off for 30 s
  (`HIDDEN_RETRY_AFTER`, per purpose, so a broken My Day host cannot block file fetches) and the
  decision is recorded in the turn log (`hidden-session … created|failed`). The `attachments`
  extension itself also moved off stdio on the server side (one streamable-HTTP process per
  agent instead of one per session) — see `services/llm/AGENTS.md`.

### Fixed — a stale run id can no longer leave a chat saying "working…"

- **A `session_info_update` repeating the run id of a turn that had already ended re-armed
  it.** The client marks a chat busy the moment it sees an id, and there is no second end to
  wait for — so the chat showed `working…`, the composer switched to "Queue message…", and a
  message typed there was *parked instead of sent* (nothing appeared inline until a refresh
  reset the turn state). Measured 2026-11-08 on a roam chat, whose resync touches re-announce
  the last run. A run the SERVER said ended (`activeRunId: null`, or the `session/prompt`
  reply) is now inert; `turn_lost` deliberately does not record it, because a wire that
  dropped mid-turn leaves the run alive on the host and its re-announcement is the only way
  to re-adopt the chat (both cases pinned by tests).
- **`/compact` and other queued prompts are the victims, not the cause**: with `busy` stuck,
  `send` queues rather than sends.

### Fixed — sending a message no longer re-renders the previous reply as raw Markdown

- The transcript painted "the newest row renders as plain text while a turn runs" — but right
  after a send the newest row is still the PREVIOUS reply, so its Markdown flipped to raw
  `**stars**` and backticks and stayed that way. Plain text is now driven by the core's own
  chunks: `AppendText` marks the ONE bubble being written to (`ConnectionManager.streamingRowId`),
  and the turn's end clears it so the bubble re-renders once as full Markdown.

### Fixed — a chat that will not load now says so instead of spinning forever

- **`session/load` had no timeout on either wire.** A load the host never answers held
  that chat's load slot for the whole await, so the client showed a spinner with nothing
  to report AND every retry of the same chat queued behind the first one — a chat could
  stop opening for good. Reproduced sequence: a turn running in one roam chat, a
  `/compact` in a second, then opening a third (a peer is ONE connection, so both turns
  and the open share one pipe; each open also makes the host build a fresh agent with
  its MCP extensions, which is where the time goes). The load is now bounded generously
  (`session::load_request`, 10 min — a full replay of a long session is legitimately
  minutes), frees the slot, and reports an open failure the client can retry.
- The wait is shared by both transports by construction: `replay_held` is the ONE
  `session/load` lifecycle, so a peer and the main socket fail the same way.

### Fixed — the roam cache fix was inert; the wrapper dropped it

- **`PrefixHost` did not forward the two stamp accessors.** The peer's paint plan asks
  its host for the freshness baseline (`listed_stamp`) and whether the store is truncated
  (`is_incomplete`); `PrefixHost` sits between the peer and the core, and inherited the
  TRAIT DEFAULTS instead of forwarding. So the peer went on comparing its cached
  transcript against its own session list — the drift that makes every open replay a
  tail — and treated an incomplete store as settled. The fix in 0.2.78 was therefore a
  no-op on roam; both accessors are now forwarded, with a regression test that would
  have caught it (a default that silently returns `""`/`false` is invisible to the
  compiler).
- Same trace: a share whose file had to be COPIED in (an import root) kept the caller's
  path, so the client fetched a path the store refuses and the row stayed a card reading
  `ValueError: '…' is outside the attachments directory`. The share reply's path now wins
  (0.2.80).


### Fixed — a picture shared from an import root now downloads, and paints

- **The row pointed at the wrong path.** A share whose file the extension had to COPY
  in (anything outside the attachments store — ComfyUI's `/mnt/data/comfyui/output`, for
  instance) returns the path it landed at, but the core kept the path the model *passed*
  and the client fetched that. The store refuses it, so the row stayed a card reading
  `ValueError: '…' is outside the attachments directory` instead of the picture —
  measured 2026-11-06 on a render shared straight from ComfyUI's output dir, while the
  same image shared by its store path rendered inline. The share reply is now the
  authority on where the bytes are (the name still comes from the call, because a stored
  copy is hash-prefixed).


### Fixed — a roam chat no longer re-fetches itself on every switch

- **Two stamps for one fact.** A peer chat's cached transcript is stamped with the
  core's `updatedAt` baseline (`save_cache_for`), but the peer decided freshness by
  comparing it against its OWN session list — a second copy of the same field that
  only moves on `session_info_update`, while a turn end re-baselines the core from a
  `session/info` probe. Once they disagreed they never agreed again, so `plan_paint`
  answered "stale" for every roam chat forever and each open merged a 100-message
  replay tail: opening or switching re-downloaded the conversation, every time. The
  plan now reads `DispatchHost::listed_stamp` — the one map the cache is written
  with — and falls back to the peer's list only for a session the core has never
  stamped. `DispatchHost::is_incomplete` is read the same way (the peer passed a
  hard-coded `false`).
- **A peer re-baselines after a load, like the main wire.** The spine probes its
  stamp after every replay; the peer never did, so a chat fetched with a bounded
  tail kept the stamp it had before that fetch and could not be recognised as
  current next time. It now probes (and persists) after a successful `session/load`.
- **Superseded opens are dropped instead of replayed.** Every open is a whole
  `session/load` awaited on the peer's single command loop, so tapping through four
  chats queued four full loads and the chat you finally landed on waited behind all
  of them — the "switch too much and it hangs" half of the report. A queued open is
  now coalesced into the newest one; other queued commands keep their order.


### Fixed — the tools sheet lists what the chat could have, not just what it has

- **The sheet offered only the chat's own lease.** It was built from
  `session/extensions/list`, the extensions a session was started with — so a chat whose
  lease predated an extension (a restart, a config edit, an old conversation) had no way to
  see that extension, let alone add it: the row simply was not there. Both clients now show
  the CATALOG of the server the chat lives on, unioned with the lease, with the switch state
  still decided by the lease.
- **A roam chat's catalog comes from its PEER.** `config/extensions/list` takes no session
  id, so the shim always asked the MAIN connection — where a phone that only talks to a
  peer has nothing at all, and the desktop reported the local server's rows as if they were
  the peer's. New `extension_catalog(session_id)` asks that method on the session's own
  connection and answers `on_extension_catalog(session_id, …)`; the C ABI is 12. The main
  connection's list is unchanged and still what the settings screen edits, so a peer-only
  key can never be written into this box's `config.yaml`.
- The peer note in the sheet now says only "this chat lives on <peer> — changes apply
  there": the "only extensions already in the chat are listed" caveat is gone, because it
  is no longer true.


### Fixed — a shared image is the picture's size, and a tap enlarges it

- **The frame hugs the picture.** Both clients sized the preview to the whole column, so
  a narrow image floated in the middle of a wide empty box. The frame (and on Android the
  image itself) now takes the picture's own aspect ratio, capped at 340x300dp on the phone
  and 200px tall on the desktop, and is anchored left.
- **A tap enlarges it.** A saved picture opens a full-window view over a dim backdrop —
  tap anywhere (or Escape) to close. On the phone that view carries "Open", because an
  inline image is deliberately never exported to Downloads and is otherwise only reachable
  through the core's private cache.
- The desktop's viewer is centred by coordinates rather than reparented to `Overlay`,
  which Qt warns about as a binding loop on every card it instantiates.
- `ImageCard`'s natural size is now ASSIGNED by the `Image` on decode instead of bound to
  it: a property binding to an id the component has not instantiated yet evaluates once to
  `undefined` and never runs again, so the size stayed 0 and every picture quietly fell
  back to a full-width frame.

### Added — an image the agent shares is shown, inline

- **A shared image paints as the picture.** The transcript still carries a reference and
  the bytes are still pulled on demand (a blob in a tool result is re-sent on every replay
  and shown to the model), but a raster image is now the reply's own content rather than a
  chip describing it: both clients fetch it as its row appears and paint it inline, and a
  tap opens the full-size copy. Raster only — PNG/JPEG/GIF/WebP/BMP/HEIC/AVIF up to 8 MiB —
  because neither toolkit can decode SVG, and an empty frame reads as a broken picture
  rather than as a file. Android keeps the private cached copy for inline images instead of
  exporting them to Downloads, since a `MediaStore` `content://` URI is not decodable by
  `BitmapFactory`; the tap still opens it through the FileProvider.
- The predicate is duplicated by necessity (`Files.kt` `isInlineImage`, `ChatPage.qml`
  `inlineImage`, ledger row `ui.fileInlineImage`) and pinned by tests on both sides:
  `InlineImageTest` on the JVM, `tst_imagecard.qml` for the card.

### Fixed — a thread tap opens the thread, and its cards are cards

- **The tap binds the chat itself.** `open_thread` used to have the CORE open the session;
  its `Ready` arrived for an id the client never asked to display, so every late-Ready
  guard refused it and the tap left the reader in the previous chat — usually the
  Assistant thread — while the panel showed an area that was not on screen. The core now
  only RESOLVES (map, or a fresh mint) and answers `on_thread_ready`; the client opens that
  id through its ordinary path. A label the mirror already carries opens immediately.
- **`current_thread_label` is the map and nothing else.** It used to fall back to "the label
  we last asked for", which leaked: when an open never landed, that label stuck and the
  panel painted one area's cards above every later conversation — including roam chats,
  which have no thread.
- **The panel paints the same cards My Day does**, not a one-line restatement of each row,
  and it no longer restores a saved "collapsed" — a `rememberSaveable` from an earlier
  build brought the chevron back over the cards.

### Fixed — My Day opens inline, not folded

- **A thread group starts OPEN.** Both clients defaulted its header to collapsed, so a
  label holding several rows showed only "N items" behind a chevron — a number you cannot
  act on, and not the inline board that was asked for. The state now records the groups you
  CLOSED, so open is the default and the chevron only takes rows away.

### Fixed — threads actually open with their context

- **The composer cleared for real.** Opening a thread sent an EMPTY draft, and the chat
  screen treated an empty one as "no instruction" (`if (input.isBlank()) input = pending`),
  so the previous chat's text — usually the "About item …" line — came back into a
  brand-new thread. The draft is now an instruction: empty means start clean.
- **The opening line lands even on a thread that already existed.** The relay that writes
  it (`notify__thread_note`) gained `once`: it writes only while the conversation is
  empty, so the core can re-offer the line on every open. That repaired every thread minted
  before the extension was wired (they had opened blank) and makes a mint-time failure
  self-healing rather than permanent.
- **A seed failure is no longer silent.** Both seed paths log the error instead of
  swallowing it — the silence is why a batch of threads opened blank with no way to tell.
- **The context donut no longer lies.** `usage` is the last `usage_update` seen and goose
  only sends one DURING a turn, so the previous chat's reading survived a session switch and
  a freshly opened thread (one seeded line, no turns) showed a nearly-full ring. Both
  clients now clear it on a switch: no donut is honest, the wrong donut is not.

### Added

- **The agent can hand you a file, in the chat.** A tool that shares one
  (`attachments__attachment_share`) now produces a card in the transcript with
  the file's name, type and size, and tapping it downloads the file and opens it
  — no Nextcloud link, no pasted path. The card carries a **reference only**: the
  bytes are pulled on demand in 512 KiB chunks over the ACP connection that is
  already open, so nothing enters the conversation. That is a measurement, not a
  preference — a tool result containing an embedded file does reach the client,
  but goose stores it verbatim in the session, re-sends it on every replay and
  shows it to the model (a 1 MiB PDF would cost ~350k tokens of context per
  turn), while the card costs ~200 bytes. Downloads land content-addressed in the
  client's cache, so a second tap — or reopening the chat — costs no round trip.
  `attachment_share` / `attachment_read` are new tools on the `attachments`
  extension; they only share from the attachments directory, so a
  prompt-injected agent cannot hand you the container's keys.

### Changed

- **A thread now has exactly ONE conversation, and the assistant makes it before
  you ask.** The label → session map moved to the server (assistant-state
  `thread_sessions`, schema v6) and rides every My Day refresh as
  `threads: {label: sessionId}`; the core mints the missing ones — a real session
  filed under the assistant project, named `Thread: <Label>`, created without
  binding so it never moves the chat you are reading — and both clients open
  through it. Two devices used to keep private maps, which forked a conversation
  between them: on 2026-11-01 "Thread: Global entry" existed twice, 82 and 99
  messages, 21 minutes apart. A dead link is dropped by the core at the open
  failure, and a failed map read keeps the previous map rather than pretending no
  thread has a chat (which is what minted the duplicates).
- **The assistant's actions now land in the thread they belong to.** A new
  `thread_note(label, text)` tool appends one line into that area's own
  conversation — "Closed: the Ramp approval — Heike owns it now" — so opening a
  thread later reads as a log of what was actually done instead of a blank page.
  Deterministic and cheap (one row, no model turn), never a substitute for
  `notify` (that is what reaches you), and declined rather than failed when the
  thread has no conversation yet. The briefing, morning digest and reconcile
  sweep all call it.

- **My Day is a timeline: every row says when it arrived, and the list is
  ordered by that.** An item now carries `first_seen` (and a closed one
  `closed_at`) all the way from assistant-state to the row — they were on the
  wire from the start and the core's projection dropped them, which is why
  nothing on screen had a date. Each row prints "added 17:36" for today, "added
  yesterday", "added Mon" within the week and "added Oct 24" beyond it, a
  handed-over task says "started …", and a closed one says "closed …". The
  in-play list and "Recently done" are sorted **newest first** on that stamp:
  with a date on every row, a salience-ordered list reads as dates scattered at
  random. Rows with no stamp (an older server) sort last rather than to the top.

- **My Day: the rows inside a thread are indented, on both clients.** A label with
  more than one entry paints a header, and its cards used to sit flush with that
  header's own edges — so a group read as a list of siblings of its chevron
  rather than as contents. A row behind a header now steps in from the start
  edge (20 dp on Android, one spacing step on the desktop) while keeping its
  right edge, which is what makes the nesting legible instead of merely
  narrower. A row with no header never moves.

- **Android: a downloaded share lands in `Downloads/Grouse`, not in the app's
  private data.** The core has to write somewhere it can write unaided, so it
  still fetches into `filesDir/files/`; the client now copies the finished file
  into the public Downloads collection through MediaStore (a pending row until
  the bytes are complete, so a half-written installer can never be opened) and
  deletes the private copy. The card says "saved to Downloads" and opens the
  public URI. Below API 29 the public directory needs a storage permission, so
  those devices keep the private copy and the FileProvider path.

### Fixed

- **A chat opens at its bottom, and the jump-to-bottom arrow gets there in one
  press — on both clients.** "Going to the bottom" was a one-shot scroll in each
  client, but the end of a transcript moves afterwards: a new row is inserted at
  the newest position (which pushes the reader up one message), the newest bubble
  measures itself only when it is first composed (markdown re-parse, code blocks,
  attachment cards, images), the waiting bubble appears on send, and the keyboard
  resizes the viewport. So the scroll landed on the end as it was *estimated* at
  that instant, which is why an opened chat sat a message short of the bottom, why
  the arrow sometimes needed two presses (the first spent the distance that had
  appeared since the last measurement), and why sending while at the bottom left
  the new message below the fold. Both clients now treat "at the bottom" as a
  mode driven from the list's own layout: Android follows on every change to the
  item count / newest row's measured size / viewport height and decides whether to
  keep following when a scroll *settles*; the desktop re-pins in bounded passes
  and stops only when a pass lands at the end with the content height unchanged
  (the old loop stopped at the first `atYEnd` sample, which is also true while the
  transcript is still short). Also: sending pins on both clients, the desktop's
  jump button is now offered whenever the view is not at the end (it used to need
  two viewports of overscroll), and its per-chat scroll memory stores the distance
  from the end rather than `contentY` — the core fills history in pages, so the
  same reading position is a different absolute offset on every open.
  Opening at the *first unread* message is still not possible: neither client nor
  the core tracks a read marker, so the choice is the very bottom.

- **The desktop's bundled core can no longer be stale.** Found while chasing "the
  desktop isn't rescaling images": `core/target/release/libgrouse_core.so` on the
  build host was from 2026-10-29 07:41, seven hours before the outbound image
  policy landed, so it exported neither `grouse_set_image_rescale` nor
  `grouse_send_prompt_with_paths` — a bundle built from it would have shipped a
  desktop with no image rescaling and no file attachments, and nothing in the app
  would have said so. `build-flatpak.sh` now asserts those symbols exist and that
  the lib is newer than every `core/**/*.rs`.

### Added

- **A parity ratchet: no client may grow a surface the other does not have.**
  `docs/PARITY.md` is the ledger, `scripts/check-parity.py` is the check, and
  `core/grouse-core/src/surface.rs` is the inventory — compile-guarded, so
  adding a field to `Item`, an op to `TranscriptOp` or a callback to
  `CoreListener` breaks the core build until the ledger dispositions it. A
  `yes:` cell must cite a real token in that client's source; an `excluded:`
  needs a reason and moves a pinned counter. `Item.files` shipped on the phone
  and was invisible on the desktop for a release with every test green — this
  is the test that would have failed.
- **The image policy is testable on its own** (`imgrescale::apply`), with a test
  that feeds it the exact `{"blocks":[{"Image":{"mime_type":…,"data":…}}]}` JSON
  the desktop's `promptJson()` emits — so "the policy covers both clients" is a
  test rather than a comment.

## [0.2.61] - 2026-11-02

### Added

- **The desktop draws attachment cards too**, from the same record the phone
  does (`Item.files`): icon by kind, name, and `kind · size`. Before this a
  non-image attachment on the desktop was invisible in the transcript — the
  send-time chip queue was only populated for prompts that carried inline
  blocks, so a PDF that uploaded perfectly showed up as nothing at all.
- **A replayed chat shows its attachments again.** goose stores the *rendered*
  prompt, so an attachment comes back as its own link stub — a JSON object where
  the message had been, and nothing saying a file was attached. The core now
  splits the stub out at ingest: the row shows the user's message and a file
  card (name recovered exactly, kind from the name, no size — the stub carries
  none). A file-carrying prompt also adopts its own echo now, which it previously
  could not (the stub text never matched what the user typed), so a reopened
  thread no longer lists the same question twice.

### Fixed

- **The name in the card is YOUR file name, not our sanitised one.** The upload
  server rewrites a name to be safe on disk (`Q3 report (final).pdf` →
  `Q3-report-final-.pdf`, spaces to dashes) and was reporting that form back, so
  every client captioned a file the user never named. The rename is now confined
  to the path: `commit` returns the picker's name verbatim, and the transcript,
  the card and the `resource_link` all use it.
- Nothing is renamed any more on the way in, which also retires 0.2.60's
  extension-appending: a file called `document 513` stays `document 513`.

## [0.2.60] - 2026-11-01

### Added

- **An attached file looks like a file.** The composer chip and the sent bubble
  both draw a card: an icon chosen by kind (PDF, document, spreadsheet,
  presentation, image, audio, video, archive, code, text), the file's name, and
  its size. Before this an attachment was a chip reading just the name — and,
  once sent, nothing at all: the bubble carried a count
  (`Item.attachments`) that said "1 attachment" whether or not anything reached
  the server.
- **The bubble's cards survive a reload.** They are drawn from the row's own
  record (`Item.files`: name, MIME, bytes) rather than from a client-side queue,
  so a replayed chat still says what it carried.

### Fixed

- **A file whose picker name has no extension gets one from its MIME.**
  Android's SAF hands back `document-513` for some providers, which the agent
  then had to identify by content (`file`, `head -c`) and which read as an
  unnamed blob in a bubble; it is now stored and linked as `document-513.pdf`.
  The picker's own name always wins when it has a suffix — this only fills a
  hole.

## [0.2.59] - 2026-11-01

### Added

- **Attach any file, and the agent actually receives it.** Files are uploaded to
  goose's `attachments` extension and the prompt carries a `resource_link` instead
  of the bytes. This is a bug fix wearing a feature's clothes: goose silently
  DROPS a `resource` content block whose contents are a base64 `blob` — no
  placeholder, no error — so attaching a PDF showed a chip, echoed "1
  attachment", and delivered nothing. The server resolves the link itself: a text
  file is inlined as its contents (no bytes on the wire), a PDF/docx/xlsx becomes
  a path the agent reads with its own tools, and extraction happens server-side.
- **Prompt rows name the files they carried.** `Item.files` records name, MIME,
  size, server path and sha256, so an attachment is identifiable rather than a
  count.
- **Streaming upload.** The app hands the core a `FileSource` and the core pulls
  8 MiB at a time, so a 100 MB file never exists whole in either language. The
  desktop, being a local app, passes paths instead and the core opens them.
- **Desktop attachments work at all** for non-text files. The desktop had the same
  bug in its own shape (it read the file and sent a blob); it now uploads by path.

### Changed

- Text files attached on the desktop are uploaded rather than inlined client-side.
  Same result at the model, one code path instead of two.
- A prompt whose upload fails is NOT sent, and says so. A message that silently
  lost an attachment is the failure this release removes.

## [0.2.58] - 2026-11-01

### Added

- **Chats load recent-first, and the history behind them arrives a page at a time.**
  Opening a chat this device had not seen was all-or-nothing: `session/load` went out
  with no `_meta.replayTail`, so the server streamed the WHOLE conversation, the core
  ingested it silently and painted 60 rows at the end — measured on the Assistant
  thread, **4,221 messages before the first row appeared**. Every load is bounded now
  (1 message for a settled, current cache; 100 for a stale one it merges; **80** when
  there is nothing to paint), and the reply's `_meta.replaySkipped` is kept as the
  **backlog**: history the server holds that this client has not fetched. That number
  is what keeps `has_older` true at the store's own origin, so a tail-first open is a
  conversation with more behind it rather than a 60-row one.
  `load_older` serves the store first and then fetches ONE page. goose has no
  backwards cursor, so a page is a LONGER trailing window — doubling, floored at the
  rows held plus a page — which makes a 4,221-message chat seven pages and ~2x the
  transcript on the wire, where a linear crawl would re-send it seventeen times.
  Measured live on a 2,012-message chat: `replaySkipped` 1576 -> 1494 -> 1324 -> 992 ->
  376 -> 0 in six pages, the union of which is exactly the whole replay-visible
  conversation, 28.7 MiB total, 300-570 ms a page after a 2 s cold first.
  A page lands in a scratch store (`SessionHub::dispatch_store` routes that key's
  notifications to it), so a half-ingested page cannot touch the transcript on screen;
  its rows are deduped by item id, because a tail measured from the end of a
  conversation that grew between pages can overlap what we already hold; and they are
  spliced in FRONT stamped strictly below every position the client holds, so the
  client prepends them in order when it asks and nothing moves before it does. A
  background fill walks the rest in, one page per 600 ms, while the chat is displayed
  and idle, and the cache records whether it reaches the origin — a fresh-but-partial
  cache still paints instantly *and* still pages.
  The robustness is a set of guards, each for a corruption it prevents: no page while
  a turn is in flight (its rows would go to the scratch store), while a replay owns the
  session, or while another page is in flight; a prompt sent during a page is parked
  and flushed after; the store's rebuild generation is captured before the page and
  compared after, so a paint that landed meanwhile discards it instead of grafting one
  conversation's history onto another's; a page that makes no progress closes the
  cursor, and two failures close it until the next open, so a wire that cannot serve
  pages never turns scroll-back into a retry storm; and a reconnect replay never asks
  for LESS than the store already holds, so bounding it cannot truncate the transcript
  it resumes.

- **Desktop: My Day, thread chats, and a `task` push that brings the page up.** The
  desktop client catches up with the last four phone releases. **My Day** takes the
  chat area (`Mgr.myDayVisible`, opened from the sidebar, left with "Back to chat" —
  opening any conversation also returns): the assistant card with a one-line composer,
  then one Open list that interleaves handed-over work with open loops and groups them
  by thread label (a label holding more than one row collapses; a single-entry label
  never does), then Snoozed, then Recently done. The four intents are the server's own
  vocabulary — close with the outcome line it requires, snooze to the next 05:00, wake
  (a snooze into the past), refresh — and the rows come from the same deterministic
  `tools/call` the phone reads, so there is no model turn anywhere on the page.
  **Discuss** opens the thread's own conversation: a real session filed under the
  assistant PROJECT (slug read from the core via a new `grouse_assistant_project`, so
  the filing and the list filter that hides those sessions can never drift), renamed
  `Thread: …`, remembered label → session in QSettings, and drawn with that thread's
  rows collapsed above its transcript. A stale mapping is dropped when the open
  FAILS, not by testing it against `session/list` — thread chats are filtered out of
  every list, which is exactly the bug the phone had. `src/myday.cpp` is the pure half
  (envelope decode + due/wake/thread/meta formatters, clock injected) with
  `tests/tst_myday` on it, and the page's grouping and delegate tap-throughs are
  covered by a QuickTest. A `task` push now opens My Day when the window is inactive
  (the only time a notification is shown) and otherwise just refreshes the lists.
  Two small parity fixes ride along: **New Chat clears the composer** (the field
  outlives `newChat()`, so a draft used to follow you into the next conversation), and
  phone-side, a thread chat is no longer forgotten-and-recreated on every Discuss.

- **Push: a `task` type that lands on My Day, and a tab that refreshes on arrival.**
  Handed-over work that reaches `review` now posts its own notification type instead of
  riding as a briefing, because the two want different destinations: a briefing has no
  single row to open, a task does — the row, its result line and the rest of the thread
  are on My Day. The tap deep-links there and the tab re-reads on arrival (deterministic
  `tools/call`, no model turn), and **every** proactive push now refreshes the lists, so
  a fresh notification can no longer sit over a stale tab. `notify` gained
  `target: thread|tasks` on the sender side; an older client treats an unknown type as a
  briefing — a correct notification with the wrong destination, never silence. The
  show/don't-show rule is unchanged and still one implementation in `notify.rs`.

- **A thread chat now lives in the assistant PROJECT, and the project stays out of
  every chat list.** discussing a thread files its session under the `assistant`
  goose project, which is what makes the persona apply: goose injects a filed
  session's project instructions into its prompts, so the model answers as the
  assistant without the client pasting anything in. The other half is subtraction —
  that project's sessions are the assistant's working memory for an area, not chats
  in the user's list, so the core drops them from `session/list` (main and peer) and
  drops the project from `sources/list`. It is one rule in one place because both
  clients inherit it; the way into those chats is My Day's thread groups. Their cwds
  are still recorded, because a thread chat is opened BY ID and `session/load`
  rewrites the working dir from the cwd sent — dropping the side-table entry would
  quietly move it on the first resume.

- **My Day: threads group, and each one opens its own conversation.** A thread label
  with more than one thing in play now renders as a collapsible row — name, count,
  chevron, and **Discuss** — and expands in place to its items and handed-over work.
  A single-entry label gets no header: nesting one row under a chevron costs a tap to
  reveal the identical thing, and the last count was 21 in-play entries over 19
  labels, so a header per label would have been all headers and no rows. Expansion
  survives rotation (the state is a separator-joined string, because a `Set` is not
  Bundle-friendly).

- **A thread chat: one real goose session per thread, with the thread painted in.**
  Discuss creates the session once per label, renames it `Thread: …`, remembers its id
  (a title is not a safe key — you can rename it and goose can auto-name it) and
  returns to it on the next tap. It is an ordinary session, so it carries every
  globally-enabled extension — assistant-state, k_ir, chatrecall, memory — with no
  scoping or faking. Above the conversation it shows that thread's open loops and
  handed-over work, collapsed to "3 open · 1 handed over", refreshed on entry (the
  same deterministic `on_tasks` payload the tab reads; no model turn).
  Tapping a **labelled** item now opens its thread chat instead of the always-on
  assistant thread; an unlabelled one still goes to the assistant thread, since it has
  no thread to open. Either way the item id rides in the prefilled line.

- **My Day: handed-over work, above the loops.** assistant-state v4 (2026-11-01)
  split "an act" out of "a fact": an `item` is a loop that needs attention, a
  `task` is something you handed over — `running` while it works, `review` when it
  stopped and is waiting for a look, with a one-line result and the paths it left
  in the agent's workspace. This tab now paints those (`running`/`review` only) in
  a **Handed over** section above Open: `review` rows are tinted and say "ready for
  review", running ones show what was asked for, and the whole card taps through to
  the session that did the work. **No new ABI** — the core grew a third section in
  the existing `on_tasks` envelope (`tasks`, projected by its own field list, with
  `request` trimmed to 300 characters since every byte crosses the FFI) and the app
  parses it alongside `open`/`done`. A server older than v4 has no `task_list`,
  which surfaces as `errors.tasks` rather than an empty section that would read
  like "nothing was handed over".

- **My Day: the Assistant tab, with the assistant's own working state under it.**
  Android's drawer loses the "Assistant" button and gains **My Day** (still gated
  by the Assistant switch): the always-on assistant thread at the top — status
  dot from briefing recency, its last line, and a composer that sends straight
  into the thread — then the assistant-state items that are open, then the ones
  recently closed with the line that closed them. Each open item can be closed
  (`done` / `dropped`, both asked for a one-line outcome, which is what stops the
  next briefing re-raising it), snoozed a day, or tapped through to the assistant
  thread for a discussion. The lists come from assistant-state over a
  deterministic `_goose/unstable/tools/call` — **no model turn**, so the tab opens
  in milliseconds instead of paying a 60k-token prefill to ask "what is open" —
  and because goose refuses an app tool call outside `auto` mode, the core binds
  them to one hidden, never-prompted `auto` session rather than disarming the chat
  thread's approvals (CONTRACT §3.6). New core surface: `on_tasks` on
  `CoreListener`, and `tasks_refresh`/`task_close`/`task_snooze`/`task_react` as
  intents. This is a listener-table ABI change: `GROUSE_ABI_VERSION` is now **6**
  (`on_tasks` appended last; the desktop's `corebridge.h` mirrors the table, and
  `Manager` gained `tasksJson` + the four invokables — the desktop has no My Day
  surface yet). No push for task state: the core refreshes on tab open, on the
  refresh affordance, and after every action.

- **My Day: the item's thread is a label again.** assistant-state schema v3
  (2026-10-29) dropped its `thread` table — an item now carries one nullable
  label naming its area, and one label can hold many items over its life — so
  `state_items` answers `thread` as a string where it used to answer
  `{slug, title}`. The app still read the object shape, which meant the label
  silently disappeared from every row. The core now normalises both shapes to
  one string (`tasks.rs::normalise_thread`, blank dropped) and the row renders
  it humanised ("Chami billing") instead of the raw slug. No ABI change: the
  `on_tasks` payload only loses a nesting level. Grouping rows by label was
  deliberately NOT added — measured against the live store, 21 open/snoozed
  items span 19 labels (two labels hold two items each), so collapsing would
  cost a tap to reveal one row; the label on the row says the same thing today.

- **Tap an inline chat image to expand it.** Attached images in a user
  bubble open fullscreen on tap: Android launches a fullscreen dialog
  (black backdrop, tap anywhere to close), and the desktop opens a modal
  overlay over the window (click or Escape to close). The inline thumbnail
  is unchanged; this just keeps the pixels available at full size in both
  clients.

- **Attached images are rescaled in the core before sending (toggle, default
  on).** A phone camera photo otherwise rides the prompt — and every later
  turn's re-sent history — as megabytes of base64. The core now downscales
  every outbound image to a 1600 px long edge at `send_prompt` (one
  transform covers the wire payload, the echoed row and the transcript):
  JPEG re-encodes at q80, PNG keeps its format and transparency, WebP/HEIC
  or an unreadable payload passes through unchanged with an advisory
  alert. Both clients expose the toggle in Settings ("Rescale attached
  images" / "Rescale attached images for sending"), persisted locally,
  on by default.

- **A message sent mid-turn now parks as a card above the composer, on both
  clients (0.2.39).** Sending while a reply streams used to steer the running
  turn silently (desktop) or park invisibly behind a "1 queued" count (both).
  A steer REDIRECTS the reply being written — the agent drops what it was saying
  and answers the new message instead — so it can no longer be a side effect of
  pressing send. The message now slides up as a card with a **Queued** label and
  the reason it is waiting (`sends when this turn ends`, `with attachment — …`,
  `not connected — sends when it reconnects`), plus **Steer** to promote it into
  the live turn and **✕** to discard it. Steering is offered only while this
  chat owns a live run id (the key the server validates against) and only for a
  text-only message: a steer carries no blocks, so one with an attachment keeps
  waiting rather than losing the file. The queue is also per chat on the desktop
  now — it used to be one global FIFO cleared whenever a chat was opened or
  started, which meant a prompt parked in chat A could be delivered into chat B,
  and switching chats silently threw away input. Draining, counting, and Stop's
  discard all name the on-screen chat, matching Android.

- **The turn log can be copied, and it survives the dialog.** The stuck-turn
  readout was a 40-line ring buffer behind a scrollable dialog, which meant the
  one line that mattered could be off-screen and the only way to read it was a
  screenshot. The app-side log now keeps 200 lines, mirrors every line to logcat
  under the `GrouseTurn` tag, and appends to `files/turn.log` in app-private
  storage (pulled with `adb shell run-as id.gauvin.grouse cat files/turn.log`).
  The dialog gained a **Copy** button.

- **The desktop can answer the two structured requests it used to drop (0.2.38).** A recipe
  that declares parameters, and an MCP tool that asks a question
  (`elicitation/create`), both park a responder on the server side and the turn
  waits on it — so a client with no form for them did not merely lose a feature,
  it hung the run until the request timed out. Both families now land in one
  `FormDialog`: booleans as checkboxes, `enum`/`oneOf` schemas as a ComboBox
  (with `valueRole`, or `currentValue` hands back the model item), everything
  else as a text field, with `required` gating submit. Recipe parameters answer
  as strings with submit|cancel — a decline is a cancel there — while an
  elicitation sends typed values with accept|decline|cancel. Every exit answers
  the request, including Escape and the window close, because a dropped request
  is a hung turn rather than a dismissed dialog. The core parks one responder
  per family, so a second request of the same family replaces the first queued
  form instead of stacking behind a request the server already abandoned.

- **A delegate's own tool calls are visible (0.2.38).** A `delegate` call carries the
  sub-agent's calls, which both clients were dropping on the floor: the chip
  said "4 tool calls" and nothing showed what they were. The item already
  carries them (`steps`), so the desktop now has a `steps` role, a *n* steps
  line on the chip header, and a `name · detail` list inside the open chip —
  the same rows Android renders.

- **Debug diagnostics are a switch on both clients, off by default (0.2.38).** The turn
  log and the live turn-state readout show internal state rather than
  conversation, so they now sit behind Settings → *Developer diagnostics*
  (Android: Experimental). Off, the chat title's long-press does nothing and the
  typing indicator has no polling behind it — the readout's `produceState` loop
  runs only while the switch is on. The core keeps the log either way; the flag
  is pure UI, stored per client (`debug_tools`), so turning it on does not
  change what the core does. The desktop's copy of the log is a dialog with
  Copy/Reload and the same live turn-state line.

- **Steps are labelled while the turn runs, not only when it ends.** A step's
  chip used to keep the provisional label (the thinking's first line) until the
  whole turn finished, which is most of what a reader actually sees. Now the
  moment a call opens a NEW step, the step before it is closed and its label is
  requested — debounced, so a fast loop coalesces into one request per quiet gap,
  and serialised against the end-of-turn pass so two prompts never share the
  hidden session. Measured on a real turn: `Creating temp directory and timestamp
  file` landed before the turn ended, and the remaining steps' labels followed
  right after it. A step with no absorbed thinking is labelled from its call
  titles instead of being skipped, since goose narrates between steps and the
  call after a narration opens a step with nothing thought directly above it.

- **The pulse is where the waiting is.** The thinking row and the "Grouse is
  thinking…" line tick `…` as well, so a turn in progress always shows movement —
  a chip's own pulse only lasts as long as its tool call, which for a shell
  command is under a second.

- **A running step's chip pulses.** While a step is actually working its label
  ticks `…` (and the collapsed run shows a spinner instead of the wrench), so a
  live chip reads as "Looking up the game time…" and settles the instant it
  finishes. It animates only while *this chat's* turn is in flight: a replayed
  row whose completion the server never re-sent keeps `in_progress` forever, and a
  chip pulsing in a finished chat would claim work that is not happening.

- **Concurrent turns, one per chat.** A reply can stream in a roam chat while
  another runs on a different peer or on the main connection: in-flight state is
  keyed per session, each chat keeps its own queue, and a completion clears only
  its own chat. Switching to a running chat restores its spinner and steer key
  instead of showing it idle; a prompt queued in a background chat starts when
  that chat's turn ends, even while another chat is on screen.

### Changed

- **Android: a drop reconnects in the background, and says so with a dot.** The chat
  title no longer turns into "not connected — tap to reconnect": the header keeps the
  conversation's name and the link state becomes one small dot — green connected,
  slowly blinking amber while it retries on the existing backoff, red once
  auto-reconnect has given up — and tapping the dot opens the connection settings. A
  roam peer is drawn the same way by colouring its endpoint bubble, and tapping that
  bubble opens THAT endpoint's settings. A reconnect never opens a different chat, on
  either transport.

- **Android: scroll-back says when it is waiting on the server.** Past what this device
  has already fetched, an older batch is a round trip now, so the top of the list
  carries a "loading older messages…" row while the core pages the wire — instead of
  the list simply stopping with nothing to show for the gesture.

- **Desktop: the fenced-code pane follows the palette.** It painted
  `Kirigami.Theme.view`, which in this app's custom palette resolves to the platform's
  light view background: a white card inside a dark bubble, with the theme's warm text
  on it (measured off a screenshot: 1.7:1). It now tints the text colour over whatever
  the bubble is — a subtle card in either scheme, ~8:1 — and the syntax palette is
  picked from the TEXT colour's lightness rather than `colorScheme`, which could
  disagree with the palette and put light-theme token colors on a dark pane. The copy
  button moved into a header row beside the language label, so it no longer floats on
  top of the first line of code, and a fence with no language is left monochrome:
  coloring every timestamp and port in a pasted log turned the pane into confetti.
  The horizontal bar is an overlay, so a pane whose content just fit its height had
  its last line underneath it; the bar's height is now reserved inside the scrollable
  content, and the pane grows by it.

- **Reload is a real rebuild, and it says how far along it is.** A refresh trusted
  a settled cache and merged a bounded tail, which is right for an open and
  useless for a transcript known to be wrong — so the reload path (`RefreshMode::Full`,
  the Reload button on the desktop and the pull-up handle on the phone) now
  DELETES that session's cache files instead of merely disbelieving their stamp,
  clears the painted chat and replays the whole thing from the server. Nothing
  stale is left on disk to be merged into or re-saved from, which is the thing a
  reload exists to escape.
  It is **single-flight per session**: a second reload while one is in flight is
  dropped rather than restarting the rebuild, and both clients disable the gesture
  while it runs. Progress arrives on a new listener event (`on_replay_progress`,
  ABI 7) as `loaded` / `total` counted in MESSAGES — distinct message ids the
  replay ingested, against the server's `messageCount` — so a long thread shows
  "412 / 4215" beside a 3px bar instead of a spinner that means nothing. `done`
  is the terminal event, so no client has to guess when to put the bar away.

- **Code blocks have a copy button.** A small icon sits at each fenced
  block's top-right (a sibling of the scroll pane, so it does not scroll
  away with the content): one tap copies the raw code; the button flips
  to a check briefly to acknowledge. Desktop (`CodeFence` ToolButton →
  `Mgr.copyToClipboard`) and Android (`CodeCopyButton` in `CodeBlock.kt`
  → `LocalClipboardManager`).

- **A failed `session/set_config_option` is now visible instead of silent.** (peer refused, timed out,
  peer dropped) previously just left the dropdown on its old value (the core
  only updated state on `Ok`). The core now emits the new advisory
  `ConnectionStatus::Alert(message)`: the Android app shows a toast, and the
  desktop prints the message in the status bar — without flipping either
  client's online/turn state (that is what `Error` means, and this isn't it).

- **Roam chat lists sort newest-first everywhere.** Android already sorted the
  Roam tab per peer by parsed `updatedAt`, but its parser gave up on timestamps
  missing an offset (all tie at 0, and the ascending-id tie-break then reads
  exactly as "most recent chat at the bottom"); it now also accepts naive
  datetime shapes. The desktop applied NO sort at all to a peer's list
  (`RoamListModel` took the core's JSON verbatim) — it now stable-sorts
  newest-first as well.

- **Compaction and context-window status are now keyed to the session on
  screen.** The core's custom-notification dispatch (`status_message`,
  `usage_update`, `message_usage`) drops any notification whose `sessionId` is
  not the displayed chat: goose's own scheduled runs compact constantly, and
  their status lines (and token numbers) were reaching whichever client window
  happened to be idle — the root of the random "compacting" spinner. The
  `usage_update` branch is NEW: before, the custom channel carried no
  context-window data at all, so a roam session's context bar (which only
  receives custom notifications) never refreshed. This is a listener-table ABI
  change (the surface gained `on_usage`); bump `GROUSE_ABI_VERSION` to 4 and
  mirror in `corebridge` — both done.

- **Only the phrases goose uses for a RUNNING compaction arm the spinner**
  (desktop + Android both matched any status text containing "compact"). The
  arm strings are the three goose emits ("Exceeded auto-compact threshold of
  N%", "goose is compacting the conversation...", "Context limit reached.
  Compacting to continue conversation...") and the terminators are
  complete/error/failed/cleared; the end of the turn clears it as a backstop,
  and the desktop/Android now display goose's actual status line verbatim
  instead of a static "Compacting…" placeholder.

- **The parked-message card reads like a card, not a clipped row.** Its text shared a
  `RowLayout` with the Steer/✕ buttons, so it never got the card's width and broke off
  mid-sentence under them, and the card's height came from a row whose implicit height
  lagged the wrap. It is three bands now: a "Queued" badge with the note
  ("sends when this turn ends", or the attachment caveat) and a proper close button
  across the top, the message at full width with up to three lines, and Steer
  right-aligned below out of the reading path.

- **The APK that GitHub CI publishes is now signed with the release key.** The
  workflow built the debug variant and let it fall back to the runner's throwaway
  debug keystore, which GitHub regenerates on every run — so the artifact could not
  install over an installed release-signed build (`INSTALL_FAILED_UPDATE_INCOMPATIBLE`,
  same code, different signer) and no two CI builds upgraded each other either. It
  now configures the same keystore the release workflow uses, and a verification step
  compares the APK's certificate against the keystore's and **fails the build** if
  they differ, so a silent fallback cannot ship.

- **The desktop transcript no longer keeps every bubble alive for the life of a
  chat.** `cacheBuffer` was 20000px ("keep every delegate realized", which
  stabilised the scrollbar) while each scroll-back prepends another 40 rows from
  the core's 60-item window — so a long read grew the live set without bound, and
  every row had already paid for all four bubble variants (user, agent, tool chip,
  tool group) because they share one delegate. The cache is bounded and rows are
  recycled, which is what made scrolling smooth again. Per-row UI state (thinking
  bubbles, tool chips) moved into the model and is keyed by a stable row uid
  rather than the row index, so it survives both scrolling away and being recycled.

- **The newest chip is labelled too, instead of waiting for the next step.** A
  step's chip appears when its call lands, and by then the thinking that opened it
  is finished — so it was never actually "still being thought". It is now
  labelled like every other step, which means the chip under the reader's eye
  stops showing a raw first line of thinking. The turn's last step is rewritten
  once more when the turn ends, since a run can gain calls after its first label.

- **A turn that has gone quiet says why.** After 20 s with nothing arriving while
  a chat is "working", the typing line gains `· run <id|none> · wire-busy|idle ·
  quiet <n>s`. That is the whole diagnosis: a live run id means goose still owns
  a run (something in the turn is hung), no run id means goose already closed it
  and the end signal never reached the client.

- **A tool run is now one chip per step, labelled with what it set out to do.**
  A turn used to collapse its whole loop into one chip carrying a paraphrase of
  the model's first thought ("The user is asking what time the Yankees ga…"), with
  the rest of the thinking and every call hidden inside it. Now a burst of
  thinking plus the calls it ran is ONE step — its own chip — so a turn reads as
  its intentions in order: *Looking up the Yankees game time* → *Checking your
  calendar for conflicts* → the answer. Calls that share a step (parallel calls,
  nothing thought between them) still collapse into one chip, since they are one
  decision. Issue #13 collapsed the loop into a single run when a chip could only
  show a count; with a label per step the loop reads better as its steps.

- **The step labels are written as intentions.** The end-of-turn summarizer (the
  existing hidden session — no second model) now asks for what the step *set out
  to do*, in the agent's own voice, and forbids quoting the thinking or starting
  with "The user": measured against the live model, "The user is asking what time
  the Yankees play today" becomes "Searching for today's Yankees game time". A
  turn's steps are capped at 40 per rewrite; past that the provisional label (the
  thinking's first line) stands.

### Fixed

- **Android: the Assistant tab opened a blank chat instead of the assistant thread.**
  The thread had been filed into the assistant PROJECT, and that project is invisible to
  every chat list by design (its sessions are the assistant's per-area working chats,
  reached from My Day) — so a lookup by title found nothing and the tab minted a fresh
  "New Chat" on every tap. Measured cost: a 4,221-message conversation that looked gone.
  A cached id is authoritative and the list is a hint — the staleness signal is the open
  FAILING (grouse#19), which is where a cached id is dropped — so the thread now opens by
  its id even when no list mentions it, and `openThreadChat`'s mapping already worked
  that way. The thread itself was re-filed out of the project on the server.

- **A reload that was cancelled could wedge a chat forever.** `begin_replay` puts a
  session in the "replaying" set and only a completed load removed it, so a
  `session/load` that never returned — a roam peer's link dying under it, the task being
  dropped, a laptop going to sleep — left the session marked forever: a forced reload
  refused to run (`replaying` is the single-flight gate), and the client's reload bar
  spun with nothing to report. A drop guard now ends the replay and releases the held
  emissions however the future ends, and the phone disarms its own bar after 8 s so a
  command a disconnected peer legitimately discards cannot leave a dead handle.

- **Desktop: a reply containing a fenced code block rendered as raw markdown.**
  `ensureRowHtml` splits such a row into `blocks` and deliberately leaves `html`
  empty (each code chunk gets its own horizontal scroller), but the delegate read
  that one role as `mdel.blocks` — the only role in the file not read through the
  model. Roles are context properties on a delegate, not members of the delegate
  `Item`, so it was always `undefined`: `hasBlocks` never became true, the flat
  `TextEdit` stayed visible with an empty `html` and fell back to `messageText`,
  and the code panes were handed `undefined` too. The wrapper now exposes
  `messageBlocks`, like every other role.

- **Desktop: the newest bubble stayed raw markdown until the next message.**
  A row's `html` is computed once, at its authoritative upsert, and the streaming
  deltas clear it on purpose (RichText re-parses the whole document every frame).
  That leaves the TAIL depending on the turn-end seal: a late or lost `run_ended`
  kept the last bubble showing its source until the following message re-sealed it
  — which is why the previous bubble seemed to fix itself one message later.
  `renderTail()` now renders the tail once the reply has been quiet for 700 ms,
  independent of the seal, and skips it when the row did not change.

- **Desktop: the window failed to load at all once My Day shipped.** `main.qml`
  instantiates `MyDayPage`, but `ui/MyDayPage.qml` was never added to the
  `qt_add_resources` list in `CMakeLists.txt`, so the type did not exist at runtime
  and `QQmlApplicationEngine` failed the whole component
  (`qrc:/main.qml:750:13: MyDayPage is not a type`) — host build and flatpak alike,
  nothing rendered. Registered it with the other pages.

- **`tst_myday`'s meta-line case only passed in UTC.** It built `now` as a
  machine-local `QDateTime` and fed it `…T18:00:00Z` snooze strings, so "wakes in 6h"
  was the expectation only in a UTC zone: in US Mountain 18:00Z *is* 12:00 local, the
  delta was zero and the row read "wakes now". `now` is pinned to UTC, as in the
  `wakeLabel` case above it.

- **Desktop: a fenced code block came with a blank bubble at each end, and a message
  without one was split anyway.** `markdownBlocks` pushed a newline into the prose
  accumulator *before* flushing it, so a fence at the start of a message (or one closed
  at its end) emitted a whitespace-only prose chunk — and `markdownToHtml("\n")` is a
  complete HTML document with an empty body, i.e. a live element in the bubble that
  occupies space and shows nothing. It also answered "blocks" for a message with no
  fence at all, which is the caller's cue to split; prose-only messages now return an
  empty list and take the single-document path, and whitespace-only prose is dropped
  rather than rendered. Three `tst_markdown` cases had been failing on this and were
  assumed to be pre-existing breakage, which is how it shipped.

- **Every due date read backwards.** `ChronoUnit.DAYS.between(a, b)` is `b - a`, and the call
  had `now` and the due date the wrong way round, so the sign of every branch inverted: the
  year-end-review item due **2026-11-06** (seven days in the future) rendered "overdue 7d",
  and the flu shot fifteen days past its Oct 15 date rendered "due in 15d". Nothing failed
  loudly, because a due date is only ever read by a human and the briefing titles carry their
  own prose — "eight days past its Oct 15 due date" sat directly above "due in 15d" and the
  contradiction stayed invisible on screen. The fix is the argument order. `DueLabelTest`
  pins both directions, today/tomorrow, the two-week switch to weeks, a naive datetime, and
  junk/blank input.

- **A new chat started with the previous chat's draft.** `input` is `rememberSaveable`, and
  starting a chat while already on the chat screen pops the `chat` route and pushes it again —
  Compose reuses the composition slot across that, so the holder (and the half-typed message,
  and any picked attachments) came straight back and the "new" chat was born pre-filled.
  Nothing in the core needed changing; `newSession()` now bumps `freshChatSeq` and the chat
  screen empties the composer once per bump, so a rotation cannot eat a draft you are still
  writing while an explicit "New chat" always starts clean.

- **My Day's "Open" did nothing visible.** `openAssistant()` only *selects* the thread in
  the core, and My Day is its own route — so the tap switched the chat behind the screen
  and left you looking at My Day. It read as a dead button, and the next back press
  revealed a chat you never asked to open. The card's Open, the composer, and a row's
  tap-through now all go through one `toChat()` that navigates, so every entry point on
  the tab lands in the conversation.

- **Snooze looked like it did nothing.** The write always worked (assistant-state
  flips the item to `snoozed` with a `snooze_until`, and the pulse log records it),
  but the tab re-read the same open list and painted the row *identically* —
  server-side a snoozed item is still open, just quiet, and the core was not even
  carrying `snooze_until` across the FFI. Now the core keeps that field, My Day
  splits the open list into **Open** and **Snoozed** (muted card, wake time in the
  meta line), and a snoozed row's Snooze button becomes **Wake**. Snooze also
  means *tomorrow morning* (next 05:00 local) rather than "+24h": an evening tap
  used to land after the 06:00 digest and skip a whole day of the assistant's
  attention. A snooze whose time has passed reads as open again, which is what the
  server's own wake pass does on its next rank.

- **My Day read "briefed never" (red dot) on any device that had not received a
  briefing push since install.** The status dot was driven by `lastBriefingAt`,
  which the PUSH path stamps — so a fresh install, or one with push off, showed a
  dead assistant over a healthy one. It now takes whichever is newer of that
  stamp and the Assistant thread's own `updatedAt` (briefings append to the
  thread; nothing else moves it while the assistant is idle), and when neither is
  known it shows **no dot and no claim**: an unknown age is not a stale one.

- **Due dates rendered as raw ISO.** `due_at` is usually a bare date
  (`2026-07-05`), which `relativeTime` cannot parse, so rows read "due
  2026-07-05". A dedicated `dueLabel` says what a reader needs instead —
  "overdue 16w", "overdue 8d", "due today", "due in 3d".

- **Tapping an item now discusses THAT item.** It opens the assistant thread with
  `About item <id> (<title>): ` already in the composer instead of an empty chat:
  the id is the handle that lets the assistant call `state_items`/`state_close`
  on the item on screen rather than guessing. A one-shot `pendingDraft` carries
  it in and is consumed on entry, so it never resurfaces on a later visit.

- **User images were flattened to `[image]` in the transcript on replay.**
  ACP is fine: goose sends the full base64 image in every `session/update`
  chunk, live and on `session/load`. The core's own `content_block_text()`
  collapsed every non-text ContentBlock into a placeholder, so anything that
  re-opened or reloaded a chat lost the pixels. The core now carries images
  natively: `Item.images` (data URIs, ABI 5) is filled at send time by the
  echoed prompt and on replay by `append_image` (deduping into the adopted
  echo row), and both clients render from it — the old text-matching pixel
  queues remain harmless fallbacks.

- **Roam chats lost all per-message stats (tok/s, TTFT, tokens) and
  compaction/context status.** The ABI-4 custom-notification gate above keys on
  the DISPLAYED session id, and a peer chat displays `roam:<label>:<raw>` — but
  `RoamPeer` forwarded goose's custom notifications (`message_usage`,
  `status_message`, `usage_update`) with the server's NAKED sessionId, so every
  one of them for an open roam chat failed the gate and was silently dropped.
  `RoamPeer` now namespaces the key (`roam:<label>:<raw>`) before dispatch.
  Main-wire chats were unaffected (their two ids already match).

- **Reload on the desktop now forces the replay.** A click used to be the QUICK
  refresh — a freshness probe that re-loads the newest row and repaints nothing when
  the cache already matches the server — so on an unchanged chat the button silently
  did nothing, and the force path existed only behind a long-press nobody discovers.
  A click is the full replay now (`reloadSessionFromStart`), which is what the label
  promises and what Android already offers as its own explicit action; `refreshSession`
  (Quick) stays for the automatic paths.

- **A Reload press on a roam chat could do nothing at all.** `RoamPeer::open_session_with`
  accepted only `Ready | Connecting` and returned silently for every other status, and
  `Syncing` is a real one (a resync, a reconnect's sync) — so a reload pressed in that
  window issued no request, no status and no error, on peers only; the main wire has no
  such gate. It accepts `Syncing` now, which is safe for the same reason `Connecting` is:
  the command queue lives on the peer, so the command is buffered and runs when the loop
  picks it up. (The Reload button itself is unchanged in intent: a click is the QUICK
  refresh — it probes the newest row and suppresses the repaint when the cache is
  current — and press-and-hold is the full replay, as its tooltip says.)

- **A chat opens at its newest message, on both clients.** Both snapped once, then
  let the transcript paint over the top of that jump: rows are realized lazily (and
  recycled) on the desktop, and Android inserts each batch at the head of a
  `reverseLayout` list, so in both cases the view drifted up and left the reader a
  few messages short of the end. The desktop now re-pins until the list reports
  `atYEnd`; Android snaps until the transcript stops growing, or the reader takes
  over. Neither client tracks unread state, so every open is "newest".

- **Expansion stayed on the wrong message after a scroll-back.** `MessageListModel`
  keyed per-row UI state (a thinking bubble's open state) by row index while
  `prepend()` shifted every row and never remapped it: open a bubble, scroll up
  once, and a different bubble came back expanded, with no `dataChanged` for the
  rows that had inherited it. Keyed by a per-row uid now, remapped by construction.

- **A roam chat showed the transport handle instead of its title.** `roam:<peer>:<id>`
  is an internal namespace; the human title lives only in the peer's session list,
  so the open now seeds from it and the list keeps an on-screen title in sync (a
  peer names a chat after its first turn, or renames it later). An untitled chat
  reads `peer · id`, never the namespace.

- **A roam chat said "loading…" forever.** The status is set locally on open and
  only the connection-level `Ready` cleared it — which a peer open never emits. The
  core's `Window` op marks the painted transcript and is the only event a
  *successful* open raises, so it settles the status now (and the same latent hole
  on the main wire: a second chat opened in the same connection).

- **The bottom of a roam session row was dead to hover and clicks.** The gap came
  from `ListView.spacing`, which belongs to no delegate: use `spacing: 0`, draw the
  gap inside the row, and let the hit target cover the whole row.

- **The desktop logged 61 "Unable to assign [undefined]" warnings per launch.** The
  roam delegate is one `Item` hosting both row layouts and a hidden branch still
  evaluates its bindings, so every role has to answer for every row type; the
  session map's own lookups are coerced too (a peer may not carry a key). A
  guardrail test now asserts every declared role is valid for both row types.

- **The Tools and Recipes dialogs clipped their right edge.** Tools put its trailing
  type tag under the overlay scrollbar (now reserved, like the chat bubbles); Recipes
  had six fixed-width cron pickers summing to ~620px in a ~500px pane, which pushed
  a horizontal scrollbar onto the whole detail area — they wrap now — and its
  provider/model row claimed fixed widths that cut off the Save button.

- **A provider could be listed twice in the model picker.** Two providers can share
  a display label (a CLI-detected entry and its API twin). An exact duplicate is
  dropped; a shared label with different values keeps both, the later one carrying
  its id so it is distinguishable.

- **A roam chat's sidebar had no rename/edit menu, and its model bar could vanish.**
  The roam rows' `MouseArea` counted only `Qt.LeftButton`, so right-click did
  nothing there — rename/archive/export/delete were reachable for main-wire chats
  only. Right-click now opens the same `sessionMenu` (already roam-aware: it hides
  "Move to project…" for `roam:` ids, and the core routes session mutations to the
  owning peer). The provider/model strip was gated on `Mgr.online` — the MAIN
  WebSocket's state — so a peer chat hid its model picker whenever the main wire was
  down, even with a working model over roam; it now gates on the session's own
  options. The pickers also rebuild on a session switch, which previously left the
  outgoing chat's provider/model on screen until that chat's config arrived.

- **The form dialog's fields never initialised.** `function reset()` collided with
  Qt 6's `Dialog` `reset` signal, so QML rejected it as an invalid override and the
  pass that filled in defaults never ran: booleans did not start `false`, enum
  pickers did not pre-select, and a server-parked form opened blank.

- **The desktop no longer prints the user's own message twice (0.2.38).** A send
  that carried attachments made `dispatchSend` append a user row of its own, and
  the core then echoed the prompt's row as it always does: two bubbles, one with
  thumbnails and one without. The echo is the only row now — the desktop instead
  queues its thumbnails against the prompt text and hands them to the core's row
  the first time an item asks for them with a non-zero attachment count, which is
  exactly how Android already did it. Matching on the count is what keeps a later
  text-only prompt with identical text from inheriting the pictures.

- **The desktop inserts by sequence, not by arrival (0.2.38).** `MessageListModel`
  appended every new item, so any row that the core delivered out of order — a
  replay's tail, a prefill's later seq — landed at the bottom of the chat instead
  of where it belongs. Insertion now walks to the first row whose `seq` outranks
  the new one and inserts before it, and appends only when nothing does. `seq` 0
  is a real position (a turn's first prompt), so the test is `>`, exactly as
  Android's `upsertBubble` does it.

- **A finished turn no longer leaves the chat stuck on "working" (0.2.37).** The
  core announced the run end correctly the whole time — the turn log showed
  `stage: announced` — and the app dropped it on its own main-thread hop: the
  listener override posted `main.post { onRunEnded(...) }`, which resolves to the
  override itself (same signature, nearer implicit receiver), so one core event
  re-posted forever instead of ever reaching `ConnectionManager.onRunEnded`. The
  reply rendered, but `busy` stayed true: the composer kept saying "working"/Stop,
  and because `activeRunId` had been cleared by the run-end notification, the next
  send went out as a new prompt instead of a steer. Every other callback already
  dodged this (`onCoreItem`, `onCoreActiveRun`, or an explicit
  `this@ConnectionManager.` — the same class of bug fixed for
  `onRoamPeerStatus`'s 744k-re-delivery storm); `onRunEnded` was the one left
  unqualified. It now posts to `onCoreRunEnded`, matching the convention, and logs
  `ffi: runEnded …` synchronously on the callback thread so a lost callback is
  distinguishable from a lost event.

- **A chat can now say why it thinks it is working.** Long-press the chat title
  for the core's turn log: prompt sent (with the wire id), run start/end, the
  `session/prompt` reply, and every end-of-turn decision — including the ones it
  had to IGNORE because no turn was in flight, printed with the keys it was
  holding. Both end-of-turn signals are invisible to a client, so when one goes
  missing this is the difference between a guess and a fact. (Replaces the
  silence watchdog: a timer papers over a lost signal instead of showing it.)

- **A turn adopted after a reconnect could never end, so the chat sat on
  "working…" until Stop.** When the link dropped mid-turn the core released the
  turn (no reply could ever arrive) — correct — but `in_flight` was emptied with
  it. If goose re-announced the *still-running* run on reconnect, the app marked
  that chat busy again on the run id while the CORE no longer knew the turn
  existed, so `finish_turn` found nothing to release when the run ended and
  emitted no `run_ended`. The reply rendered in full, the composer said "Queue
  message…", and only Stop broke out. An announced run id now counts as a turn in
  flight, so the end signal releases it. Pinned by
  `a_run_adopted_after_a_reconnect_still_ends_its_turn` (verified to fail without
  the fix).

- **The quiet readout no longer lies.** A chip's label rewrite is not progress:
  counting those Upserts kept a stuck turn reading `quiet 0s`. Only rows whose
  text, output, steps, status or role actually changed reset the timer.

- **A reopened chat showed an older turn's tool runs at the END of the chat.**
  Two loads of one session could run at once. A replay *appends* to whatever the
  store holds, so the second one's rows landed after the first one's, whatever
  part of the conversation each was at: the remote-change resync (`session/load`
  again, spawned onto the runtime) cleared the store and queued its FULL replay
  while the open's bounded-tail replay was still in flight — the open then
  painted the sliver that had landed, and the resync's rows streamed in live from
  the FIRST turn, so the newest rows on screen were the beginning of the
  conversation. Reproduced against a real session: after the race the store held
  `[the open's tail][the conversation again from its first prompt]` and the
  client's last row was a mid-conversation turn. Three changes, one per layer:
  the store now has a per-session load slot (`TranscriptStore::begin_load`), held
  for the whole paint-ingest-repaint span, so no second load can start mid-flight;
  the resync goes through the same shared lifecycle as an open
  (`session::load_with_plan`) instead of clearing the store and requesting a
  bare load — so it also holds its rows and repaints ONCE instead of replaying
  1300 messages onto the UI; and the "discard replayed rows" window a
  current-cache open uses is now one per-session decision in the core
  (`DispatchHost::begin_replay(key, suppress)` → `accepts_chat`) instead of a flag
  on the main connection with the peer hardcoding "accept everything" — which had
  made every peer open with a current cache append a SECOND copy of the last turn
  (measured: +64 rows per open).

- **A chart or MCP-app row could jump to the top of the chat.** Those two item
  projections never carried `seq`, so the row was emitted at position 0 and an
  ordered client put it above the question, not where the call happened.

- **A roam chat's recent prompts appeared twice after reopening: inline and
  again at the bottom.** Two causes, both in the reopen path. First, the peer
  wrote its own copy of the `session/load` replay lifecycle and had lost two
  steps of it — no held emissions and no merge close — so the replayed tail was
  appended onto a cache paint whose stale suffix the merge anchor had already
  truncated *in the store*. The client was never told about the truncation, so it
  kept drawing the old rows inline while the replayed copies landed after them.
  The lifecycle now lives in one place (`session::replay_session`) and both wires
  call it, so the peer cannot drift again. Second, a cached user row had no
  server identity at all: the item's `id` is the client's own `@n` key, so a
  replayed prompt could only be matched by its TEXT — a merge could not anchor on
  a prompt, and one failed match stayed at the head of the echo queue and blocked
  every later prompt from matching too. `Item::message_id` now carries the
  server's id (cache v8; a v7 file repaints once), and the echo queue is keyed by
  row uid instead of a bubble index that a paint or an anchor invalidates.

- **A roam turn could stay "thinking" until Stop was pressed.** A turn ended
  only on its `session/prompt` response, so when that response reached the app
  late or not at all the chat stayed busy and its composer queued every later
  send behind a turn nothing could finish. goose's `activeRunId: null`
  notification — which it emits *before* the response — is now a first-class
  end-of-turn signal, and whichever of the two arrives first ends the turn once
  (a late second signal is a no-op, not a second end). A dropped roam link also
  ends the turn it was carrying, instead of leaving the core believing that chat
  is still busy forever.

- **A generated session name no longer reads as "the run ended".** The
  session-name update carries only `title`/`messageCount`; reading its missing
  `activeRunId` as null cleared the steer key in the middle of a live run.
  `activeRunId` is now parsed three-state (absent / null / id).

- **Android: a send could park behind a dead turn.** When the app believed a
  turn was running, no run id was known, and the core had already closed it, the
  message was queued for a `RunEnded` that never came. It is now sent.

## [0.2.22] - 2026-10-23

### Added

- **A delegate row shows what its subagent is doing.** goose keeps subagent
  sessions off ACP, but forwards each child tool request onto the parent's
  delegate row; the row now carries those calls (name plus one line of
  arguments, bounded to the last 200). The chip shows "N steps", the expanded
  body lists them live, and a one-line strip above the composer follows a
  running delegate that is scrolled out of view — tap it to jump there. Steps
  ride the individual call, so a delegate inside a collapsed run keeps them,
  and they survive a reload.

### Changed

- **The transcript is ordered by the core, not by arrival.** Every item carries
  `seq`, its position in the store; the calls inside a tool run each carry
  their own. Clients insert by that position instead of appending, so a prompt
  echoed after the reply it prompted, a page of older rows, or a re-delivered
  row lands where it belongs.
- **The core owns the prompt row, attachments included.** One row per prompt,
  with `Item.attachments` counting the non-text blocks; the client matches its
  own pixels to that row. An image-only prompt gets a row with an empty caption.
- **A hard refresh returns the history, not a screenful.** Android drains the
  `loadOlder` pages after a FULL refresh (400 items at a time) instead of
  stopping at the newest 60.
- The C ABI exposes `grouse_abi_version()` and `on_run_ended` carries the
  session id; the desktop refuses a core library whose ABI version does not
  match the app's.

### Fixed

- **A replay could silently discard thousands of messages.** The store cap was
  2,000 bubbles; a full replay of a measured 4,761/6,161-bubble session dropped
  everything past it and wrote the truncated list back over the cache, so a
  hard refresh could never recover it. The cap is now 20,000 — a safety net for
  a pathological session, not a screenful estimate.
- **Text rows piled above the tool rows.** Only one item branch stamped a
  position, so ordered insertion put every user/agent/thought row at the top.
- **Charts, MCP apps and tool runs jumped to the top** of a refreshed chat:
  their rows carried no position, and a run's calls all shared one.
- **A roam chat's reasoning was folded into its tool runs.** A peer's
  successful open never cleared the "replaying" flag, so every thought chunk
  was treated as replay framing.
- **A main-connection replay silenced a roam peer.** The suppression window was
  connection-wide; it now applies only to the session being replayed in.
- **A turn end in one chat cleared another chat's busy state.** `on_run_ended`
  now carries the session id, and each client ignores a completion for a chat
  it is not prompting in.
- **An attachment prompt could be shown twice** (a queued one re-added by the
  client, then echoed by the core), and a text-only prompt that reused an
  earlier prompt's text inherited its thumbnails.

## [0.2.14] - 2026-10-21

### Added

- **One session pipeline for both transports.** `session.rs` now owns the ACP
  parameter builders, wire→item translation, the update dispatch, one
  transcript store per chat, the cache paint policy and the turn lifecycle.
  The WebSocket and roam transports contribute only dial/framing, reconnect
  policy, browse lists and the `roam:` id namespace.
- **Roam chats get the session features that were main-only.** MCP Apps
  hydrate, consecutive tool calls collapse into groups, a run of tools gets a
  model-written label, recipe parameter prompts and elicitation requests work,
  turn-end `status_message`/`message_usage` arrive, and multiple permission
  prompts can be answered concurrently.
- **Background chats keep their state without stealing the paint.** A chat
  updating while another is displayed accumulates silently, shows the green
  dot, and is painted once when opened.

### Changed

- Android's "reload chat" calls the core's single refresh path; the client no
  longer picks a wire. The desktop needed no change — the C ABI is unchanged.
- The hidden summarizer runs one session per connection, using the same
  hidden-session marker for both transports.

### Fixed

- **Reload chat on a roam session ignored `force`.** The refresh now resolves
  the session's owning connection and replays when asked, instead of always
  probing the main connection's bound session.
- **Steer could target the wrong chat.** It resolved the main connection's
  bound session even when the displayed chat belonged to a peer; it now steers
  the displayed session on its owner.
- **A prompt sent while a peer was re-dialing was lost.** Prompts queue per
  owner until that connection can accept them, then flush in order.
- **Remote-change resync never ran for peer sessions.** The debounced
  `session_info_update` probe → in-place `session/load` replay → re-probe now
  runs on the session's own connection.
- **One chat's failed turn marked every chat's cache incomplete.** Incomplete
  tracking is per session, so a dropped turn no longer forces unrelated chats
  to full-replay.
- **A roam turn could wedge the app busy forever.** A prompt sent while the
  peer was re-dialing has no connection to go out on, and `rpc()` returned
  without ending the turn — so `busy` stayed set with nothing left to clear it.
  Every `session/prompt` exit now ends the turn, so the client shows an error
  instead of a permanent "Grouse is thinking…".
- **Peer titles never reached the drawer.** A peer's live `session_info_update`
  carried the raw server id, which matches no `roam:<label>:<id>` chat, so
  auto-generated titles and renames only appeared after a full session re-list.
  They now carry the prefixed id.
- **Android: a send could be lost, or a queued one stranded.** The send gate was
  the *main* socket's readiness, so a roam send went out on a peer that was
  re-dialing (and died) and a send made while the core was bound elsewhere was
  silently rejected. It is now the target chat's own wire plus the core's bound
  session, and anything that cannot go out is queued — with a flush on the
  peer's `ready` to match the main Ready path. A prompt typed before any chat
  was bound is re-keyed onto the session that binds, and switching chats
  (roam included) clears the previous chat's busy/compacting state.
- **Roam transcript rows are keyed by the server's message id.** A replayed
  turn no longer folds distinct messages together because their text matched.
- **A roam prompt is echoed locally.** The question and the turn boundary
  appear before the server replies, instead of after the first chunk.

## [0.2.0] - 2026-10-12

### Fixed

- **Transcript reliability.** A cached transcript is trusted only when it is
  *settled*. A store saved while a turn was in flight — or after a mid-stream
  drop truncated one — is replayed in full on open instead of being shown
  as-is, so reopening after a drop no longer loses messages or tool calls.
- **Empty "Goose" bubbles.** goose emits the assistant's text as a
  whitespace-only message between tool calls; it no longer paints a blank
  bubble.
- **Duplicated rows after a reconnect.** A reconnect replays the whole session,
  and goose re-assigns tool-call ids on every replay. The replayed rows now
  *replace* the live transcript instead of appending onto it, so messages and
  tool chips are no longer duplicated and re-assigned ids no longer collide.
- Providers: every picker lists only providers you have actually configured
  (credentials set), not goose's broader "usable" set.
- Desktop: `build-flatpak.sh` checks for `flatpak-builder` inside the build
  container, not on the host.

### Added

- **Reload chat** — a pull-up handle on Android and a header button on desktop
  force a full replay of the current session (the escape hatch after a drop).
- **Projects at creation** — a new chat is filed under a project via
  `_meta.projectId` on `session/new`, so project chats are correct from the
  first message.
- MCP Apps render inline on desktop (QtWebEngine base app) and dock on Android,
  gated on the client capability goose requires.
- Roam: opt-in peer transport (Settings toggle), a rich per-peer transcript, and
  session metadata (snippet + message count) in the drawer.
- Desktop: UnifiedPush receive-only notifications; steering a running turn
  instead of queueing it; a thinking-effort picker beside the model.
- Recipes: master–detail layout with a cron picker and model/provider dropdowns.
- Projects and skills: editable instructions.
- Selectable message bubbles with on-demand generation stats.

### Changed

- Transcripts are now the core's **item stream** end to end on both desktop and
  Android — windowed, keyed by item id, and updated incrementally. The legacy
  flat transcript/stream channels are gone.
- Desktop: the Qt QML disk cache is disabled — it pinned old bytecode across
  in-place Flatpak updates.
- CI: CodeQL runs via advanced setup.

## [0.1] - 2026-09-12

Initial release: Android (Kotlin/Compose) and Linux desktop (Qt6/KF6 Kirigami)
clients for a self-hosted `goose serve`, over ACP (JSON-RPC 2.0) on WebSocket,
sharing one Rust core (`libgrouse_core.so`) and the roam peer transport.

[0.2.22]: https://github.com/ccgauvin94/grouse/compare/v0.2.14...v0.2.22
[0.2.14]: https://github.com/ccgauvin94/grouse/compare/v0.2.10...v0.2.14
[0.2.0]: https://github.com/ccgauvin94/grouse/compare/v0.1...v0.2.0
[0.1]: https://github.com/ccgauvin94/grouse/releases/tag/v0.1
