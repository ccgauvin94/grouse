# Repository Guidelines

This file is the single source of truth for how the grouse monorepo is organized,
how its pieces talk to each other, and how to work on it. Read it before adding a
platform, changing the wire, touching the core's public API, or editing any UI.

**How to read this repo:** this document replaces nothing and cites everything —
every path, command, and pattern here was verified against the current tree. Where
a documented convention across the repo differs from what you find, the code and
the inner contract files (`core/CONTRACT.md`, `core/grouse-core/INTERNAL.md`,
`clients/desktop/AGENTS.md`, `CONTRIBUTING.md`) govern.

### Doc ownership map

One question, one owner. Do not restate a fact in a second document: link to its
owner instead (the 2026-11-22 docs audit found four files claiming authority and
the same invariant in five).

| Kind | Owner | What it settles |
|---|---|---|
| Normative — architecture | this file (`AGENTS.md`) | how the pieces talk; protocol notes that bite |
| Normative — core API | `core/CONTRACT.md` | the uniffi interface and its listener/record semantics |
| Normative — grouse-tools | `docs/GROUSE_TOOLS_CONTRACT.md` | client/server ownership, tool namespace, compatibility, settings gates, install and shared releases |
| Normative — internal seams | `core/grouse-core/INTERNAL.md` | module boundaries and threading inside the core |
| Audit — non-ACP surface | `docs/NON_STANDARD.md` | what grouse relies on that ACP does not define (the `_goose/unstable` methods, `_meta` keys, custom notifications, and the assumptions behind them) |
| Normative — generated surface | `core/grouse-core/src/surface.rs` + generated bindings | the authoritative field / op / callback inventory, checked by `scripts/check-parity.py` (a hand-written list in prose can lag; it is not a second source of truth) |
| Normative — platform | `clients/desktop/AGENTS.md`, `clients/macos/README.md` | toolkit-specific rules |
| Rationale / design | `docs/TRANSCRIPT_MODEL.md` | why the transcript is an item stream; historical sections are marked ARCHIVE |
| Ledger | `docs/PARITY.md` + `scripts/check-parity.py` | per-client dispositions for every core surface |
| Historical record | `docs/CACHE_OPEN_AUDIT.md`, `docs/QUALITY_AUDIT_2026-11-22.md`, `docs/VOICE_AUDIT_2026-11-24.md`, `CHANGELOG.md` | what was found, fixed and shipped; never a claim about today's code without a status note |
| Front door / process | `README.md`, `CONTRIBUTING.md` | claims a newcomer can check, and how to work |

The workflow files under `.github/workflows/` own CI's jobs, triggers and required
checks — see the CI section under Development Commands.

---

## Project Overview

Grouse is a set of native chat clients for a self-hosted **goose** server
(`goose serve`, upstream goose, held by the Linux Foundation). The wire is
**ACP (JSON-RPC 2.0) over WebSocket** (and over iroh for the "roam" peer
transport). Clients expose sessions, transcripts, tools, permissions, and recipe
runs; the server owns sessions, memory, tools, and model choice — the clients
hold only caches.

Grouse-owned server capabilities live beside the clients in `server/grouse-tools/`: one versioned
MCP package with stdio and Streamable-HTTP transports. It shares the root `VERSION` and release tag
with the clients; `docs/GROUSE_TOOLS_CONTRACT.md` owns that boundary.

One implementation of client logic exists: **the Rust core in `core/`** (three
crates — see below), built on the official goose GDK (the
`agent-client-protocol` SDK, Client role; the WebSocket transport is this repo's
own `ConnectTo` implementation, because the stock `agent-client-protocol-http`
client cannot send the `X-Secret-Key` header or verify TLS the way grouse needs).
Every platform is a thin, native UI that drives that core and does not reimplement
client logic. There is no cross-platform UI framework and no shared app view —
MCP App templates are the one HTML surface, rendered in a WebView (Android,
desktop with QtWebEngine) or the user's browser (desktop loopback bridge), never
as app chrome.

## Architecture & Data Flow

### One Rust core, many thin native UIs

`core/` holds three crates, split along the stable/unstable line plus the roam
transport:

- **`grouse-core`** — the stable ACP surface on the official
  `agent-client-protocol` SDK: initialize handshake, session lifecycle,
  prompt/streaming, tools, permissions, config, and the standard `session/update`
  tags. `session.rs` is the single session layer shared by both transports —
  ACP parameter builders, wire→item translators, the `PaintPlan` cache policy,
  the `SessionHub` store + display gate, the `session/update` dispatch, and the
  one `ChatEndpoint` transmit surface. The transports own only their wire:
  `transport.rs` + `spine.rs` for the WebSocket (`ConnectTo` sending the
  `X-Secret-Key` header; WebPKI-verifying TLS with an `accept_invalid_certs`
  opt-out) and `roam.rs` for iroh peers. It also carries the hand-written C ABI
  (`capi.rs`) and the client-shared policy modules (`notify.rs`, `speak.rs`,
  `summarize.rs`).
- **`grouse-roam-core`** — the roam transport: iroh peer dialing, device identity,
  connection cards, and the authenticated byte duplex ACP is framed over. An rlib
  dependency of `grouse-core` (the roam uniffi package is exported from
  `libgrouse_core.so`), so no separate `.so` ships; its own `grc_*` C ABI
  (`src/capi.rs`) is currently unused in-tree — the desktop dials roam through the
  core.
- **`grouse-unstable`** — the retirement boundary for the goose-fork
  `_goose/unstable/*` shim: it re-exports `GrouseUnstable` (implemented in
  `grouse-core/src/unstable.rs` + the session mutators in `lib.rs`) and pins the
  disconnected no-op contract. The shim also carries the SDK's
  `unstable_elicitation` feature and the goose-custom
  `status_message`/`message_usage` notifications, and shrinks as the GDK absorbs
  each feature upstream.

### The uniffi contract is the API boundary

The core's public surface is defined once — as the uniffi interface — and exposed
twice: the generated bindings, and a hand-written C ABI (`capi.rs`) that mirrors
the same surface for the desktop. Nothing else may reach into the core.

- **Android (Kotlin/Compose)** consumes the uniffi-generated Kotlin bindings.
- **macOS (SwiftUI, experimental)** consumes the uniffi-generated Swift bindings.
  `clients/macos/` holds a working binding spike and the first slice of the app,
  not a supported release: Swift is not compiled in CI here, and the Linux host
  cannot build it. See `clients/macos/README.md`.
- **Linux desktop (Qt6/KF6 Kirigami)** consumes the hand-written C ABI
  (`extern "C"`, `core/grouse-core/src/capi.rs`), dlopened as `libgrouse_core.so`
  by `src/corebridge.cpp`.
- **CLI (Rust TUI, not yet written)** consumes the crates directly — no FFI.

**Rule: a change to shared behavior changes the uniffi interface (and the C ABI)
first, regenerates the bindings, then adapts each UI.** Never fork client logic
into a UI to avoid changing the contract.

### The desktop is a thin client over the C ABI

`clients/desktop/` no longer carries a client. `src/corebridge.{h,cpp}` dlopens
`libgrouse_core.so` and resolves every `grouse_*` symbol; the C ABI exposes the
whole core surface (stable + unstable) as JSON C-strings over a
`GrouseCoreListener` callback table, and `src/manager.{h,cpp}` is a thin QML
facade (`Mgr`) over it. There is no C++ ACP client, transport, or transcript
store in the tree. **A protocol fix is made in `core/` only** — a new intent or
event lands in `capi.rs` (and `corebridge`) alongside the uniffi export.
`clients/desktop/AGENTS.md` documents the C++/QML side.

Core modules that are NOT ACP plumbing, and are shared by every client:
`notify.rs` (push envelope + show/don't-show policy, CONTRACT §5.5),
`speak.rs` (markdown → sentence-sized TTS chunks), `summarize.rs` (model-written
one-line labels for a run of tool calls), `capi.rs` (the C ABI above).

### Per-platform native toolkits

|Platform|Toolkit|Binding|
|---|---|---|
|Linux desktop|Qt6 + KF6 Kirigami (QML/C++)|C ABI (`grouse_*`, dlopened `libgrouse_core.so`)|
|Android|Kotlin + Jetpack Compose|uniffi Kotlin|
|CLI|Rust TUI|direct crate dependency (placeholder — see Runtime/Tooling)|
|macOS (experimental, spike + first slice)|SwiftUI|uniffi Swift; no CI compile, no release|
|Web|deferred — not a native UI|—|

### Data flow (core model)

- **Runtime model** (`core/CONTRACT.md` §1): UI → core **intents** are
  synchronous, fire-and-forget enqueues onto the core's single tokio runtime
  (one worker thread). Outcomes arrive as typed methods on the `CoreListener`
  callback interface; **getters** return immutable `Record` snapshots. UIs marshal
  events onto their own main thread.
- **Intents** never return the result of network work; they change a state machine
  or queue a request. Outcomes arrive as events.
- **Session lifecycle** is owned by the core: `ready` ⇔ an open session id exists;
  `send_prompt`/`set_config_option`/tool queries queue per session until that
  chat's owner can accept them, then flush in order (`Core::owner_for` →
  `ChatEndpoint`). Turns are concurrent **per session** (`CoreState::in_flight`
  is a set of display ids): a reply can stream in a roam chat while another
  runs on a different peer or the main wire, and a completion clears only its
  own chat. Reconnect uses exponential backoff
  (500ms·2ⁿ, cap 15s, 6 attempts, reset on Ready; none on explicit `disconnect`);
  a roam peer re-dials on the same curve with its own budget. Remote-change
  resync debounces `session_info_update` (1.5s) → probes
  `_goose/unstable/session/info` on the session's owner → in-place
  `session/load` replay → re-probes at 8s ×3, for main and peer sessions alike.
  **Binding a session is also displaying it** (`hub.display` + `replace_rich`), so
  a reconnect must name a chat only when the client is actually showing one:
  `connect_resume` binds, `connect_attach` binds NOTHING (for a screen a peer owns,
  or none), and `connected()` — not `ready()` — is the "may I reuse this wire?"
  question. Getting this wrong repaints a roam chat with the last main chat
  (measured 2026-11-22). The same rule holds on the roam wire: the peer's
  supervisor reconnect resume (`RoamPeer::resume_owed`) re-opens its owed session
  only while that session is the displayed chat — a resume that claimed the
  global gate while the reader was on a main chat gate-dropped that chat's echo,
  turn rows and reply (gh#138, 2026-12-25).
- **One session pipeline, two transports.** `core/grouse-core/src/session.rs`
  owns the ACP params, wire payload translation, cache paint policy, one
  `TranscriptStore` per display session id (`SessionHub`), and the single
  `session/update` dispatch. `spine::Conn` and `roam::RoamPeer` contribute only
  dial/framing, reconnect policy, browse-mode session list, and id namespace
  (`roam:`); a background session accumulates silently (green dot) until it is
  displayed.
- **The transcript crosses the boundary as rich items**, never as a republished
  list: `on_item` carries `Upsert`/`AppendText`/`AppendOutput`/`Remove`/`Reset`/
  `Window` ops keyed by item id, the core windows what it paints (newest ~60) and
  serves older items on request. See `docs/TRANSCRIPT_MODEL.md`.
- **Push is receive-only.** The repo ships no sender; the core only decodes the
  envelope and decides whether to show (one policy, `notify.rs`), and each client
  only registers/receives (Android's UnifiedPush connector, the desktop's
  `pushclient.cpp`). See `docs/NOTIFICATIONS.md`.

### Protocol notes that matter

The server is `goose serve`; the wire is ACP over WebSocket. These details bite;
keep them when extending the core.

- **`_goose/unstable/*` lives in `grouse-unstable`, a compatibility shim — not
  the core's identity.** Those methods come from a goose fork; the GDK is
  absorbing them upstream. Prefer the GDK surface for new work. The shim's
  methods are implemented in `grouse-core/src/unstable.rs` plus the session
  mutators in `lib.rs`; the `grouse-unstable` crate is the retirement boundary
  (re-export + the disconnected no-op contract tests). In use:
  `session/steer|export|info|update|rename|archive|unarchive`,
  `session/project/update`, `session/working-dir/update`,
  `session/recipe/request-params`, `session/conversation/truncate`,
  `session/extensions/list|add|remove`, `tools/list|call`,
  `sources/list|create|update|delete` (`type: project|skill`),
  `recipes/list|save|delete|schedule`, `schedules/list|update|pause|run-now`,
  `config/read|upsert|read-all|remove` (`isSecret` on the read/upsert/remove variants; explicit reads are emitted as `config:<key>` or `secret:<key>` so the two stores cannot collide),
  `config/extensions/list|set-enabled|add`,
  `providers/list`, `providers/config/read`, `providers/supported-models/list`,
  `resources/read`, `dictation/config|transcribe`. `session/delete` is the one
  plain (non-`_goose`) method the clients use for deletion.
- **`session_info_update`** is the server's notification that a session changed —
  including changes by another client. It carries `_meta.goose.activeRunId`, the
  live run id required to steer (`session/steer` sends `expectedRunId`). Debounce
  bursts and re-probe via `_goose/unstable/session/info` rather than full resync.
- **A cached transcript is trusted only when it is *settled*.** A store saved
  while a turn is in flight (or after it ended in error because the wire dropped
  mid-stream) is written with an empty freshness stamp (the file's `updatedAt`
  field, which holds `messages:<n>`, not a time), so it can never suppress the
  replay that would complete it; a settled-but-stale cache merges a bounded tail,
  an incomplete one repaints provisionally behind a tail big enough to replace
  what it painted. A session with a **turn in flight** is the exception:
  nothing is painted and the open BINDS LOCALLY with NO `session/load`, because
  the server persists a message only when it finishes, so a replay cannot
  contain the reply being streamed — and one that replaces the store deletes it
  (2026-11-21). On the live wire the connection streaming the turn is already
  attached to the session, so the bind only moves the core's active session id
  (and re-emits the chat's cached config); a `session/load` there was pointless
  and worse, its suppression window dropped the live chunks that arrived while
  it answered (gh#111).
  `refresh_session(id, mode)` is the clients' "reload chat" action: `Quick` lets
  freshness decide (so an unchanged chat reloads nothing, and a dropped turn —
  whose cache carries an empty stamp — still replays), `Full` deletes the cache
  and replays from the server. Either way the replay is ingested silently and
  lands as the difference from what the client shows — nothing for an unchanged
  chat, a full newest-window repaint only when it showed nothing (grouse#18;
  `core/CONTRACT.md` §3.2).
- **Loading is recent-first and paged, and that is the default path.** Every
  `session/load` carries `_meta.replayTail` (1 for a settled fresh cache, 100 for
  a stale-cache merge, **80** when there is nothing to paint — it used to be
  unbounded, so an uncached open of the 4,221-message Assistant thread streamed
  everything before the first row appeared). The reply's `_meta.replaySkipped` is
  the BACKLOG: history the server holds that this client has not fetched, which is
  what keeps `has_older` true at the store's own origin. `load_older` serves the
  store first and then fetches ONE page — goose has no backwards cursor, so a page
  is a LONGER trailing window (doubling, floored at the rows held plus a page), its
  rows are ingested into a scratch store (`SessionHub::dispatch_store`) and spliced
  in FRONT of the real one, stamped below every position the client holds, so the
  transcript on screen is untouched until the client asks for them. A bounded
  background fill prefetches a small backlog while the chat is displayed and
  idle (`FILL_MAX_BACKLOG` / `FILL_MAX_TAIL`); a deeper history stays on demand
  so a huge thread's fill cannot re-stream its whole conversation over the live
  wire and stall the next chat's `session/load`. The cache records whether it
  reaches the origin, so a partial cache still paints instantly and still pages.
  Full contract: `docs/TRANSCRIPT_MODEL.md` §Windows.
- **A failed open never substitutes a session** (grouse#19). `session/load` a
  server rejects (stale/archived) reports `on_session_open_failed` and leaves the
  connection with no session bound; a fresh empty session silently becoming the
  active chat is what made a tapped thread open blank.
- **roam** is ACP over iroh direct peer streams (`goose serve --roam`): same
  JSON-RPC, newline-framed (ACP ByteStreams framing, identical to goose on stdio),
  over an iroh connection between two peers instead of a WebSocket to a host.
  **Roam peers are parallel connections, not replacements** for the main
  connection. Sessions bound to a peer use the `roam:<peer>:<id>` id prefix for
  sidebar grouping; session-bound unstable RPCs route to the owning peer. A peer
  runs the SAME `session.rs` pipeline (params, dispatch, store, cache policy,
  `ChatEndpoint`) and the same SDK handler table, so turn-end custom
  notifications (`status_message`, `message_usage`) and recipe/elicitation
  requests behave identically there; only dial/framing, the reconnect budget,
  the browse-mode list and the id namespace are peer-specific.
- **camelCase vs snake_case**: `recipes/*` and `schedules/*` params are snake_case
  (`cron_schedule`, `file_path`); nearly everything else is camelCase. **A
  misspelled param is silently dropped, not rejected.**
- **Sessions are typed by `_meta.client`.** `session/new` without it creates an
  `acp` session, which desktop and CLI never list. Each client sets its own
  `_meta.client` value on `session/new` (e.g. `"grouse-desktop"`, `"grouse"`,
  `"grouse-cli"`). `_meta.projectId` on `session/new` is persisted to goose's
  `project_id` column at creation — the stock-goose create-time project bridge
  (grouse#5 P0); after creation only the doomed
  `_goose/unstable/session/project/update` can change it.
- **`session/load` rewrites `working_dir` from the cwd you send.** Never guess a
  cwd — carry the session's real cwd from `session/list` or ask the server
  (core resolves it via `_goose/unstable/session/info`).
- **`session/new` needs an absolute cwd** that exists inside the goose container;
  goose has no default. It is asked for at connect time.
- **Recipe parameter requests** hard-fail unless the client declares
  `clientCapabilities._meta.goose.recipeParameterRequests: true` at initialize.
- **MCP Apps** hydrate only if the client declares
  `clientCapabilities._meta.goose.mcpHostCapabilities.extensions["io.modelcontextprotocol/ui"]`
  at initialize; without it goose strips the tool's `_meta.goose.mcpApp` and every app
  degrades to a plain tool chip. The server also only hydrates apps whose TOOL DEFINITION
  carries `_meta.ui.resourceUri` (not merely the call result).
- **The `assistant` project is INVISIBLE, so never resolve a session from the list
  alone.** `session::in_assistant_project` drops every session filed under the project
  slug `assistant` from the chat lists (both transports, both clients) and `sources_list`
  drops the project itself, because those sessions are the assistant's per-area working
  chats reached from My Day. A session filed there therefore cannot be found *by title*
  in any list — and the list is one 50-row PAGE unless the client follows `nextCursor`
  (the core walks every page, `Core::list_sessions`) and excludes 0-message sessions, so a
  live chat can be missing for three independent reasons. **A cached id is
  authoritative; the list is a hint.** `openThreadChat`'s mapping already worked this way
  (`threadSessionId` deliberately skips list validation); the assistant thread's lookup
  did not, and on 2026-11-01 that cost the whole conversation: the real thread
  (`20260912_61`, 4,221 messages) had been filed into the project, the tab's lookup found
  nothing, and `openAssistant` minted a blank "New Chat" on every tap. The staleness
  signal is the open FAILING (grouse#19) — that is where a cached id is dropped, never
  "it was not in the list".

- **A thread chat's context is a set of notes, keyed per ROW and re-offered on every
  open** (2026-11-12). `thread_notes` turns the board into a header note
  (`thread:<label>`, naming the area and pointing at
  `grouse-tools__state_items(thread=…)`) plus one note per row: the full title, the
  row's `detail`, and a footer naming its id, kind, state and due date. The relay
  (`grouse-tools__thread_note`, `key`) writes a note only when the conversation does not
  already mention that key, which is what makes re-offering free AND self-healing: a
  thread that gained an item gains exactly that item's note next time it is opened, one
  that is current gets nothing, and one minted before the notes carried detail is
  repaired on its next open. **The bug this replaced:** the seed was "Thread opened.
  Holding 1 item: <title clipped at 110 chars>" — no detail, so a thread asked to act on
  its own item could not answer a question about it. Measured 2026-11-12: the item's
  title said "…right before Schaible's 3:10 seminar you haven't answered about" and only
  its `detail` said "George Schaible's 15:10 seminar in PBB108"; the thread chat spent
  twenty minutes rediscovering that by tool call. The detail is where the WHO that the
  title assumes lives, so it travels with the title. `once` (write only into an EMPTY
  conversation) is gone from the core's use: it could never repair a thread whose one
  truncated line had already landed.

- **A file the server shares is a REFERENCE in the transcript, and its bytes are
  pulled on demand.** `ItemKind::File` rows carry `{name, mime, bytes, path,
  sha256}` and never the payload; `Core::fetch_file` chunks
  `grouse-tools__attachment_read` (512 KiB — roam's `RoamCodec::MAX_FRAME_BYTES`
  is 1 MiB and *drops* overflow) into `<cache>/files/<digest16>-<name>`. Putting
  the bytes in the transcript is what must not happen: a tool result with an
  embedded blob is stored verbatim in `sessions.db`, re-sent on every replay and
  shown to the model (1 MiB ≈ 350k context tokens). Three server-side traps:
  goose **drops `resource_link` in tool results**, **Code Mode hides tool results
  entirely** (the only call is `execute javascript`, empty content), and a
  client-initiated `tools/call` needs an `auto`-mode session — so the fetch runs
  on a per-endpoint hidden session (`_meta.hidden` + `set_mode auto`), never on
  the user's chat.
- **Trust boundary** for `content`/`output`/`appHtml`/chart specs: the core
  never escapes server-provided content; every UI must treat it as untrusted at
  its rendering surface and sanitize or sandbox any HTML/JS renderer. See
  `core/CONTRACT.md` §8.
- **WebSocket TLS verifies by default** (WebPKI chain + hostname; the public
  host serves a valid Let's Encrypt cert). `ServerConfig.accept_invalid_certs`
  is the documented trust-all opt-out for self-signed tailnet hosts, and
  `ca_cert_pem` trusts a private CA. There is no per-client TLS implementation
  left — both clients pass `ServerConfig` through their binding, so the desktop's
  remaining parity gap is a hardcoded `accept_invalid_certs = true` in
  `Manager::serverConfigJson()` (`clients/desktop/src/manager.cpp`), while
  Android has the user-facing verify toggle.

## Key Directories

|Path|Purpose|
|---|---|
|`core/`|Rust workspace (`core/Cargo.toml` is the workspace root — the repo root has no Cargo.toml). The three crates above. `core/CONTRACT.md` = the uniffi interface spec; `core/grouse-core/INTERNAL.md` = pinned internal module seams + threading model.|
|`core/grouse-core/src/`|`lib.rs` (uniffi surface + Core/GrouseUnstable objects), `capi.rs` (the `grouse_*` C ABI for the desktop), `transport.rs` (WsTransport), `session.rs` (the single session layer: ACP params, wire→item translation, `PaintPlan`, `SessionHub` + display gate, `DispatchHost`/`dispatch`, `ChatEndpoint`, `connect_client`), `spine.rs` (main connection: dial + handshake + reconnect + server requests), `transcript.rs` (TranscriptStore: chunks → items, the 60-item window), `cache.rs` (CacheStore: per-session transcript + tools), `unstable.rs` (the `_goose/unstable/*` shim), `roam.rs` (peer registry: iroh transport, supervisor, id namespace), `notify.rs` (push policy), `speak.rs` (TTS chunking), `summarize.rs` (tool-run labels). Bindings staged in `bindings/kotlin/`.|
|`core/grouse-roam-core/src/`|iroh transport (`lib.rs`), C ABI (`capi.rs`, `grc_*` symbols). An rlib dependency of `grouse-core` — no separate `.so` ships.|
|`server/grouse-tools/`|Grouse-owned MCP server: identity, files, notify/ask_user, state proxy and prepared send; stdio + Streamable-HTTP, wheel and container. Owned by `docs/GROUSE_TOOLS_CONTRACT.md`.|
|`clients/desktop/`|Qt6/KF6 Kirigami thin client: QML + `corebridge` (dlopen of `libgrouse_core.so`, the only wire path), plus the host-side KRunner plugin (its own `AGENTS.md` is the C++-side contract).|
|`clients/android/`|Kotlin/Compose client (app) + `grouse-core-aar` module carrying the uniffi bindings and native `.so`s.|
|`clients/cli/`|Rust TUI — **README placeholder only, no `Cargo.toml` yet.**|
|`clients/macos/`|SwiftUI **experimental** spike + first app slice, consuming uniffi Swift bindings; builds on a Mac only, no release and no Swift compile in CI (its README owns the platform notes).|
|`docs/`|`TRANSCRIPT_MODEL.md` (rationale for the item stream; historical sections marked ARCHIVE), `NOTIFICATIONS.md` (push envelope + policy), `ROAM_SESSION_LIST_FAILURE.md` (the 2026-11-09 roam outage), and the 2026-11-22 audit/historical records (see the doc ownership map).|
|`design/`|Shared design tokens (`tokens.json` + `design-language.md`), owned by the design-language workstream, not platform dirs.|
|`scripts/`|`android-env.sh` (runs a command inside the Android build image: SDK/NDK + the JDK), `build-android-libs.sh` (Android native libs + bindings), `publish-apk.sh` (verify a release-signed APK and publish it to Nextcloud), `dev-env.sh` (devcontainer wrapper on podman).|
|`.github/workflows/`|CI's source of truth for jobs, triggers and required checks (see the CI section); no duplicated table in this file.|
|`.devcontainer/`|Rocky Linux 9 dev container for the Rust core only (no Android NDK, no Qt).|

## Development Commands

All commands are the exact ones CI and the repo docs use.

### Core (Rust) — the main development loop

```sh
# Build / test the Rust workspace
cargo build --manifest-path core/Cargo.toml
cargo test  --manifest-path core/Cargo.toml

# Lint gate (CI enforces it with -D warnings)
cargo clippy --manifest-path core/Cargo.toml --all-targets --no-deps -- -D warnings
```

### Justfile recipes (top-level entrypoints)

```sh
just build         # cargo build --manifest-path core/Cargo.toml
just test          # cargo test  --manifest-path core/Cargo.toml
just tools-test    # make -C server/grouse-tools test
just version-check # python3 scripts/sync-version.py --check
just desktop       # cd clients/desktop && ./build-flatpak.sh
just android-libs  # ./scripts/build-android-libs.sh   (regenerate .so + uniffi Kotlin)
just android       # cd clients/android && ./gradlew assembleDebug
just parity        # docs/PARITY.md ratchet: self-test + the ledger check
just scan          # gitleaks detect --source .
```

### Android

```sh
just android-image                                   # build the toolchain image (once)
just android-libs                                    # rust core -> .so + uniffi Kotlin
just android                                         # debug APK
just android-release                                 # signed release APK
just publish-apk <slug>                              # verify + upload to Nextcloud
```

Everything above runs inside the `grouse-android` image
(`.devcontainer/android/Containerfile`) via `scripts/android-env.sh`, because the
host has no NDK/Android SDK. Gradle + cargo caches live in `~/.cache/grouse/`, not
the repo; the `GROUSE_*` signing vars are forwarded from your shell and the
keystore is mounted read-only at its own path. Inside the container the commands
are the plain ones:

```sh
clients/android/gradlew -p clients/android assembleDebug        # debug APK
clients/android/gradlew -p clients/android testDebugUnitTest     # JVM unit tests
```

- **A core change is not in the APK until `just android-libs` runs.** The
  committed `libgrouse_core.so` is what ships, and the APK has no way to notice
  it is stale. Bindings are regenerated too — with uniffi CLI **0.32.1**, the
  version the committed output was generated by (0.32.0 and 0.32.2 each rewrite
  it); a byte-identical diff afterwards means the public surface did not move.
  The build script remaps the cargo home and checkout root to stable path
  prefixes so the `.so` is byte-identical on a developer host and in CI; do not
  remove those flags or the freshness gate will fail for path reasons alone.
- Outputs are staged into `clients/android/grouse-core-aar/src/main/{jniLibs,kotlin}`
  and `core/grouse-core/bindings/kotlin/` and MUST be committed. CI does NOT run
  this — it builds from the committed `.so` + bindings.
- `scripts/publish-apk.sh` refuses an APK signed by anything but the release key
  (SHA-256 `95b51fd4…dd84474e`) or one whose `versionCode` is not ahead of what is
  already published, then copies into `/mnt/data/nextcloud/colin/files` and runs
  `occ files:scan` on **that one file**.
  **Scan per-file, never `--path=/colin/files`.** The Nextcloud account also holds
  an intentional synced copy of a grouse source tree
  (`colin/files/Documents/Software/Grouse/grouse/`), Rust `target/` dirs included;
  a directory-wide scan walks tens of thousands of those files and sits in
  D-state for many minutes (measured: killed at 13). The sync is deliberate —
  do not "clean it up". Bump `versionCode` in `app/build.gradle.kts`
  before every sideloaded build — a same-code install is silently skipped.
- `clients/android/env.sh` is only for a host that HAS the SDK (it sets
  `JAVA_HOME`/`ANDROID_HOME`); the container does not need it.
- Release signing is env-driven (`GROUSE_KEYSTORE`/`GROUSE_STORE_PASSWORD`/
  `GROUSE_KEY_ALIAS`/`GROUSE_KEY_PASSWORD`, or `~/services/grouse/signing/grouse-release.env`
  on the build host), with debug-signing fallback when unset.

### Linux desktop (Qt6/KF6)

```sh
distrobox enter kde-build -- bash -lc 'cmake -B build -S . -DCMAKE_BUILD_TYPE=Debug && cmake --build build -j$(nproc)'
cd clients/desktop/build && ctest --output-on-failure     # full desktop suite
just desktop                                             # Flatpak bundle
```

See `clients/desktop/AGENTS.md` for the complete desktop workflow (qmllint,
`xvfb-run` page-load check, KRunner plugin build/install, flatpak-builder footguns).

### Devcontainer

```sh
scripts/dev-env.sh                                             # interactive shell
scripts/dev-env.sh cargo build --manifest-path core/Cargo.toml  # one command
```

### Secrets

```sh
gitleaks detect --source .    # CI-gated; a commit must not contain secrets
```

### CI (`.github/workflows/`)

The workflow files themselves are the source of truth for CI's jobs, triggers and
required checks — read them before claiming that a check exists; do not duplicate
their contents here (a table of jobs goes stale the moment a workflow changes).
That directory currently holds `core.yml`, `android.yml`, `grouse-tools.yml`,
`parity.yml`, `flatpak.yml`, `codeql.yml`, `secrets.yml`, `macos.yml`, `gate.yml` and
`release.yml`. Android JVM tests, desktop `ctest` and the parity ratchet are gated
in those workflows; QML lint and the `xvfb-run` page-load check remain manual, and
`macos.yml` guards the Swift bindings without compiling Swift.

**Releases** are cut by pushing a version tag (`git tag v0.3 && git push origin
v0.3`). `release.yml` then builds the signed `assembleRelease` APK and the
Flatpak bundle and publishes them on the GitHub Release. Android signing reads
the same env vars as local builds (`GROUSE_KEYSTORE` + the three passwords); CI
prefers `GROUSE_KEYSTORE_BASE64` (+ the three password secrets) and falls back
to `GROUSE_DEBUG_KEYSTORE_B64` for a sideload-only, mutually-upgradeable
debug-signed APK. The APK is built from the **committed** native `.so` +
bindings, so run `just android-libs` and commit the result after any `core/`
change before tagging.

## Code Conventions & Common Patterns

### Rust core

- **Versioning/toolchain**: edition 2021; `core/rust-toolchain.toml` pins the
  channel to 1.97.1 (no separate MSRV declaration). CI pins the same stable
  1.97.1 (`core.yml`, `components: clippy`) and the devcontainer sets the same
  `RUST_VERSION`; `uniffi = "0.32"` and `tokio = "1"` across
  members.
- **Threading**: one tokio runtime on a worker thread; all `#[uniffi::export]`
  intents are synchronous (enqueue + return). `connect()` is the sole exception
  (bounded blocking until initialized). All network I/O, reply dispatch, and
  `CoreListener` callbacks run on the runtime thread. Request/reply uses the
  SDK's `send_request(...).block_task().await` — there is NO global request-id
  table.
- **Error handling**: FFI-facing errors are `#[derive(Debug, uniffi::Error)]`
  enums (e.g. `RoamError::Message(String)`). `thiserror`/`anyhow` appear only
  transitively; the crates hand-write boundary errors. Main-wire slices use
  `Conn::rpc(...) -> Result<Value, AcpError>`; anything that must work on either
  transport goes through a `session::ChatEndpoint` (or `session::request`, which
  applies the shared timeout policy), never a transport directly (`INTERNAL.md`
  §pinned seams).
- **Module invariants**: `transcript.rs`, `cache.rs`, `notify.rs`, `speak.rs`,
  `summarize.rs` and `session.rs` do NO network of their own (and no OS access);
  `session.rs` reaches a server only through a `ChatEndpoint`. The
  `TranscriptStore` owns bubble shaping: chunks append into a bubble keyed by
  `(role, message_id)`; live output appends, the completion update replaces;
  replay chunks are gated by message id; consecutive tool calls collapse into a
  group. `CacheStore` is dumb I/O keyed by display session id — freshness is the
  caller's job (`session::plan_paint` / `Core::save_cache_for`), and it compares a
  MESSAGE COUNT (`session::freshness_token`), never `updatedAt`: `session/list`'s
  `updatedAt` and `session/info`'s are different clocks, and the second moves on
  every `session/load`, so a cache stamped from one never matched the other.
  Protocol changes land in `session.rs` once, never once per transport.
- **The C ABI (`capi.rs`) is a second, hand-written face of the same core**: every
  symbol is `#[no_mangle] extern "C"`, `catch_unwind`-wrapped, and passes records
  as JSON C-strings that the consumer must copy inside the callback. A new intent
  or listener event lands in `capi.rs` and `clients/desktop/src/corebridge.cpp`
  in the same change — the desktop cannot reach the core any other way.
  `grouse_abi_version()` gates the listener table: the desktop refuses a library
  whose version does not match (a signature change would otherwise be a callback
  called with the wrong arity).
- **Naming**: Rust is `snake_case`; protocol JSON is `camelCase` (except
  `recipes/*`/`schedules/*` params) — do not confuse the two; a misspelled param
  is silently dropped.

### Desktop (C++/QML) — see `clients/desktop/AGENTS.md` for the full list

- camelCase everywhere: QML properties, C++ methods, `Mgr` Q_PROPERTYs.
- QML ↔ C++: read via context properties / `model.<role>`; write via Q_INVOKABLE
  + signals. **Never two-way bindings** (QQC2 TextField/TextArea break `text:`
  bindings on edit); dialogs push one-way.
- Never republish a streaming transcript as a `QVariantList` — QML treats it as a
  brand-new model (full reset, scroll jump, quadratic). Use incremental
  `insertRows` + deferred `dataChanged` (see `MessageListModel::updateDeferred`).
- Streamed chat HTML renders `Text.PlainText` while streaming and `Text.RichText`
  only at finalize (RichText re-parses every frame — quadratic).
- ComboBox with a JS array of `{value, name}` MUST set `valueRole: "value"`.
- Comments explain *why* something is not the obvious thing; do not restate code.

### Design language (`design/`)

- Tokens describe **what** a surface is, never how to draw it; each platform maps
  them to its native toolkit (QML singleton, Compose theme, etc.).
- `tokens.json` groups: `color` (raw palette + `semantic` light/dark), `type`,
  `spacing` (4dp base), `radius`, plus a `component` group. UI code consumes
  `semantic.*` and named steps (`spacing.4`, `radius.xl`) — never raw hexes, never
  magic numbers. Semantic-over-cosmetic naming; every filled role gets an `on*`
  partner.

### Cross-cutting

- **Shared behavior lands in the core, once.** A wire/protocol change is made in
  `grouse-core` — for session/ACP semantics specifically, in `session.rs`, the
  one place both transports share — reflected in `core/CONTRACT.md`, and reaches
  the UIs through the bindings — uniffi for Android (and macOS later) and the C
  ABI (`capi.rs` ↔ `clients/desktop/src/corebridge.cpp`) for the desktop. The
  desktop holds no protocol logic to mirror.
- **A live turn keeps the device awake, not just the app alive (Android).** The
  `specialUse` foreground service protects the process from reclamation; it does not
  stop the CPU from suspending and freezing the socket. Goose cancels a prompt when its
  ACP connection dies, so an Android turn owner holds a bounded partial wake lock from
  send / live-run adoption through run end or lost wire, with a short reconnect grace.
  Never hold it for an idle "persistent connection" — that is what the foreground
  service is for. Lifecycle, status and wake transitions belong in `turn.log`.
- Never hardcode a machine-specific path into a shared file.

### Scroll is a mode, not a one-shot (both clients)

- **"Go to the bottom" must be re-asserted from the list's own layout, never issued once.**
  The end of a transcript moves after any scroll: a new row is inserted at the newest
  position (which pushes the reader up one message), the newest bubble measures itself only
  when first composed (markdown re-parse, code blocks, attachment cards, decoded images), the
  waiting bubble appears on send, and the keyboard resizes the viewport. A single
  `positionViewAtEnd()` / `scrollToItem(0)` therefore lands on the end as it was *estimated*
  at that instant, which is what made an opened chat settle a message short of the bottom,
  made the jump-to-bottom arrow need two presses (the first spent the distance that had
  appeared since the last measurement), and left a sent message below the fold.
  Android (`ChatScreen.kt`) follows on every change to the item count / the newest row's
  measured size / the viewport height, and decides whether to keep following on a scroll's
  **settle**, not its start — reading the start lets the pin read its own programmatic scroll
  as "the reader took over" and then nothing recovers. The desktop (`ChatPage.qml`) pins in
  bounded passes and stops only when a pass lands at the end **with the content height
  unchanged**; stopping at the first `atYEnd` sample is wrong because that is also true while
  the transcript is still short. Sending pins on both clients.
- **The desktop's per-chat scroll memory stores the DISTANCE FROM THE END, not `contentY`.**
  The core fills history in pages, so the same reading position is a different absolute
  offset on every open; restoring the old number landed near — but not at — the previous spot.
- Opening at the *first unread* message is not possible: neither client nor the core keeps a
  read marker. The bottom is the only honest target today.

### Client parity — the ratchet (docs/PARITY.md)

- **A feature may not exist in one client alone.** Either it lands in every
  client, or it is recorded as an exclusion with a reason in `docs/PARITY.md`.
  "Nobody got to it" is not a disposition. The phone does not go first.
- **The inventory comes from the core, not from the doc.**
  `core/grouse-core/src/surface.rs` enumerates every client-visible record
  field, transcript op, item kind and listener callback, and is compile-guarded:
  it destructures `Item`/`ToolCall`/`SubagentStep`/`UploadedFile` with no `..`
  rest and matches `TranscriptOp`/`ItemKind` with no `_` arm, so a new field or
  variant breaks the core build until it is added there. The compile error is
  the ratchet's first tooth — do not silence it with `..`.
- **`python3 scripts/check-parity.py`** (CI: `.github/workflows/parity.yml`,
  locally `just parity`) then requires a ledger row per surface per ACTIVE
  client. Active is discovered from the tree, so the day `clients/cli` gains
  sources it demands a column with no edit to the checker.
- **A `yes:` cell is evidence**: `file#token`, relative to that client's root,
  and the checker greps for the token — renaming a handler breaks its own row
  instead of quietly retiring it. **An `excluded:` cell moves the pinned
  `excluded = N` count**; the number can be lowered for free and raised only on
  purpose, which is what makes opting a client out a reviewable act.
- **Pure-chrome work adds a `ui.*` row** in the same commit. Those rows are
  free-form (no compiler knows your chip exists) and are the one part of the
  ledger that rests on the reviewer rather than on CI.
- Adding a `fn on_*` to `CoreListener` is caught too: the trait gives every
  callback a default, so `surface.rs`'s `LISTENER_EVENTS` is hand-kept and the
  checker parses the trait out of `lib.rs` and fails if the two disagree.

## Important Files

|File|Role|
|---|---|
|`core/CONTRACT.md`|The uniffi interface spec — the API boundary. Read before touching the core's public surface.|
|`core/grouse-core/INTERNAL.md`|Pinned internal module seams, threading model, event fan-out rules.|
|`core/grouse-core/src/lib.rs`|uniffi surface: records/enums, `Core` + `GrouseUnstable` objects, listener fan-out, status machine, reconnect + resync orchestration.|
|`core/grouse-core/src/session.rs`|The single session layer both transports share: ACP parameter builders, timeouts, wire→item translators, `PaintPlan` cache policy, `SessionHub` + `SessionGate`, `DispatchHost`/`PrefixHost`/`dispatch`, `ChatEndpoint`, and the SDK client builder (`ClientHandlers`/`connect_client`). A protocol change lands here once.|
|`core/grouse-core/src/{spine,transport,transcript,cache,unstable,roam,notify,speak,summarize}.rs`|Main WebSocket connection (dial, handshake, reconnect, server requests) / WebSocket transport / transcript store / cache store / shim / peer registry (iroh dial, supervisor, `roam:` namespace) / push policy / TTS chunking / tool-run labels.|
|`core/grouse-core/src/capi.rs`|The `grouse_*` C ABI the desktop dlopens — the same core surface as uniffi, hand-written. Add a symbol here and to `corebridge.cpp` together.|
|`clients/desktop/src/corebridge.{h,cpp}`|The desktop's only wire path: resolve `grouse_*`, install `GrouseCoreListener`, marshal events onto the Qt main thread.|
|`core/grouse-roam-core/src/capi.rs`|C ABI for the roam transport (`grc_*` symbols) — the convention `capi.rs` above follows. No in-tree consumer today.|
|`docs/PARITY.md`, `scripts/check-parity.py`|The client-parity ledger and its ratchet — a surface the core exposes must be implemented or explicitly excluded in every client, with a source anchor as evidence.|
|`core/grouse-core/src/surface.rs`|The compile-guarded inventory of everything a client renders (record fields, transcript ops, item kinds, listener callbacks). Add a field to `Item` and this build tells you.|
|`core/Cargo.toml`|The only Cargo workspace (members: `grouse-core`, `grouse-roam-core`, `grouse-unstable`). Release profile: `opt-level = "z"`, `codegen-units = 1`, `strip`, `lto`, `panic = "unwind"` (uniffi catch_unwind must turn panics into foreign exceptions).|
|`docs/TRANSCRIPT_MODEL.md`, `docs/NOTIFICATIONS.md`|The core's item stream (ops, windowing, item ids) and the push envelope + notification policy.|
|`Justfile`|Top-level build/test/scan entrypoints (see Development Commands).|
|`CONTRIBUTING.md`|Contribution flow (one-core-first; devcontainer; per-platform extras; CI).|
|`scripts/build-android-libs.sh`, `scripts/dev-env.sh`|Android native/bindings build; devcontainer wrapper.|
|`clients/desktop/AGENTS.md`|Complete desktop contract: architecture, C++ conventions, protocol gotchas, QA.|
|`design/tokens.json`, `design/design-language.md`|Shared design tokens + rationale.|

## Runtime/Tooling Preferences

- **Rust core** (`core/`): `cargo`; std test harness; tokio runtime.
  `core/rust-toolchain.toml` pins 1.97.1 for local builds; both CI and the
  devcontainer pin the same version explicitly
  (`dtolnay/rust-toolchain@stable` with the explicit toolchain + clippy).
  Workspace release profile is size-optimized (`opt-level "z"`, `lto`, `strip`)
  because the cdylib ships inside the APK and the desktop bundle.
- **Android**: Gradle wrapper 8.9, AGP 8.5.2, Kotlin 2.0.20 (Compose +
  serialization), JDK 17, compileSdk/targetSdk 34, minSdk 26. App id
  `id.gauvin.grouse`. Native libs via `cargo ndk` (targets `aarch64-linux-android`
  + `x86_64-linux-android`) + `uniffi-bindgen` (`cargo install uniffi --features
  cli`); JNA 5.14.0@aar. **Exactly one `.so` is shipped anywhere:
  `libgrouse_core.so`** — `grouse-roam-core` is an rlib linked into it (the
  `grouse_core` uniffi package exports the roam symbols), and the desktop
  dlopens that same file.
- **Desktop**: CMake ≥ 3.16, C++17, Qt6 (Quick/Qml/QuickControls2/Widgets/DBus/
  Network; `WebEngineQuick` optional — MCP Apps render in the user's browser via
  the `AppBridge` loopback host when it is absent) + KF6 (Kirigami/CoreAddons) +
  ECM; built in a `kde-build` distrobox (Fedora) or the org.kde.Platform 6.10
  Flatpak SDK. No CMake linking against cargo-built libs — `CoreBridge` dlopens
  `libgrouse_core.so` (via `GROUSE_CORE`, the app image's `../lib`, or `/app/lib`).
- **Devcontainer**: Rocky Linux 9 (matching the home-server deployment OS),
  scoped to core only — no Android NDK or Qt inside. Run via
  `scripts/dev-env.sh` (rootless podman, `--userns=keep-id`, UID/GID build args).
- **Secrets**: gitleaks must stay clean on every commit.
- **Endpoints/config**: no secrets committed; local endpoint configuration is
  developer-specific. There is no `GOOSE_SERVER` env var.

## Testing & QA

### Rust core

- Framework: **std test only** — bare `#[test]`, no `tokio::test`, `rstest`, or
  proptest anywhere. Async spine tests drive a `FakeServer` on its own
  tokio-runtime thread via ports + recorded frames (std `mpsc`).
- Location: inline `#[cfg(test)] mod tests` in library sources
  (`grouse-core/src/{cache,notify,roam,speak,transcript,transport,unstable}.rs`;
  `grouse-roam-core/src/lib.rs`) plus integration dirs:
  - `core/grouse-core/tests/spine.rs` — ordinary end-to-end tests against an
    in-process **scripted WebSocket server** (`FakeServer`, its own tokio runtime
    thread, std `mpsc` for frames). It records every frame including the
    `X-Secret-Key`. These tests run concurrently.
  - `core/grouse-core/tests/unstable_wire.rs` — the independent unstable-shim
    wire test, in a separate integration target so its process-global connection
    registry cannot race the ordinary spine tests.
  - `core/grouse-roam-core/tests/core.rs` (identity/card units) and
    `tests/e2e.rs` — **`#[ignore = "requires a live serve --roam host and
    relay"]`**; run with `cargo test --test e2e -- --ignored --nocapture`.
- **`grouse-unstable`** holds only the re-exports + the disconnected no-op
  contract tests; the shim's behavior is tested in `grouse-core`.
- Run: `cargo test --manifest-path core/Cargo.toml`. CI runs the core suite in
  `core.yml`; other jobs (Android, desktop, parity) are defined in their own
  workflow files — see the CI section.

### Desktop

- Qt Test (`QTEST_MAIN`/`QTEST_GUILESS_MAIN`) + QtQuickTest for QML; registered
  in `clients/desktop/tests/CMakeLists.txt` (built when `BUILD_TESTING` ON).
- Suites: `tst_markdown`, `tst_messagelistmodel` (deferred/coalesced model
  updates), `tst_sessionlistmodel` (grouping / collapse / cwdFor / no-op reset
  guard), `tst_roamlistmodel`, `tst_appbridge` (the loopback MCP-Apps host),
  `tst_manager` (model invariants, the item-stream → row mapping, state/parser
  helpers and a no-crash Q_INVOKABLE smoke — **not** an intent→ABI proof: it
  passes with no core loaded and its `setInstanceForTesting` seam is unused),
  `tst_qml` (QtQuickTest: ChartBubble, ComboBox `valueRole`, RecipesDialog,
  MyDayPage).
- Run locally: `cd clients/desktop/build && ctest --output-on-failure`, or one
  suite with `ctest -R tst_manager --verbose`. CI runs these in a Fedora Qt job
  in `.github/workflows/flatpak.yml`; the Flatpak bundle job itself still builds
  with `-DBUILD_TESTING=OFF`. The desktop's wire-level protocol behavior is
  covered by `core/grouse-core/tests/spine.rs`.
- Manual QA on top: `qmllint` (static QML), `xvfb-run` page-load (silence =
  success — offscreen won't catch page-internal type errors), and a live
  `goose serve` smoke test of the changed path.

### Android

- JUnit4 JVM unit tests only (`clients/android/app/src/test/`), deliberately
  framework-free: "parsers and wire framing only — no Android framework, no
  Robolectric". No `src/androidTest/`, no Compose UI tests. `mockwebserver` is
  declared but currently unused.
- Run: `./gradlew testDebugUnitTest`. CI runs it via `android.yml`; see
  the CI section.

### Coverage

No coverage tooling is configured anywhere (no tarpaulin/llvm-cov/JaCoCo), and no
coverage expectations are stated. Tests are the repo's guardrails for the protocol
gotchas and pure logic; keep them so — do not add coverage gates.

### Known stale scaffolding (do not fixate on these)

- `clients/cli/` is a README placeholder (no `Cargo.toml`); the `just build`
  recipe deliberately builds only `core/`.
- Android CI does not regenerate native libs — the `.so` + bindings are committed;
  regenerate with `just android-libs` after core changes.
- The desktop README's "Not yet" list is stale (the features listed there exist;
  see `clients/desktop/AGENTS.md`).
