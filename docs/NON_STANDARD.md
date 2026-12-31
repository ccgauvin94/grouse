# What grouse uses that is not standard ACP

Status: **audit, 2026-12-03.** Read-only survey of `core/`, `clients/`, the goose source we
build (`/home/colin/dev/goose`, branch `phaethon-soft-enable`, `v1.59.0-18-ga1f1af857`) and the
deployment. It answers one question: *if we wanted to be a pure ACP client, what would have to
go?* It is an inventory, not a plan.

The standard of record is the schema the core actually compiles: `agent-client-protocol 2.0.0`
pins `agent-client-protocol-schema =1.5.0` (`core/Cargo.lock`; the crate's `Cargo.toml:139`).
Schema **1.9.1** is also on disk and is *not* what compiles — `Notice`/`CompactionUpdate` and
`session/delete` do not exist in 1.5.0, which is why our `session/delete` is a plain method here
even though it is schema-standard in 1.9.x.

## The headline

Almost nothing grouse speaks is **fork-only**. All 45 `_goose/unstable/*` methods, every `_meta`
convention, the custom notifications and the capability gates are present in **stock goose
v1.59.0** — they are *goose-custom*, not ACP. The private patches matter for exactly one
grouse-visible feature (the thinking-effort ladder) plus prompt-cache and security work grouse
cannot see. See §4.

What is genuinely non-standard, by count:

| kind | count | owner |
|---|---|---|
| `_goose/unstable/*` JSON-RPC methods | 45 | §1 |
| `_meta` keys written or read | 24 | §2 |
| `_goose/unstable/session/update` variants that are not `session/update` | 3 | §2 |
| unstable SDK feature gates | 1 (`unstable_elicitation`) | §2 |
| semantic assumptions ACP does not guarantee | 10 | §3 |
| client-visible surfaces with no ACP equivalent | 7 | §5 |
| operator-side MCP servers the assistant needs | 8 | §6 |
| conventions with no owner (names two pieces must agree on) | 11 | §6.2 |

## 1. `_goose/unstable/*` — 45 methods, all present upstream 1.59

All are defined in `crates/goose-sdk-types/src/custom_requests*.rs` **and** dispatched in
`crates/goose/src/acp/server/custom_dispatch.rs` at tag `v1.59.0`. **Zero are patched in, zero
are absent.** One is newer than 1.56: `context/report` (≥1.58), whose failure is already swallowed
to a log line (`unstable.rs:154`).

Grouped by what a client loses without them:

| group | methods | what disappears |
|---|---|---|
| session control | `steer`, `export`, `info`, `rename`, `archive`, `unarchive`, `project/update`, `working-dir/update`, `conversation/truncate`, `system-prompt/set` | steering, export, resync probing, chat titles, archive, project filing, hidden-session hygiene, thread context |
| extensions & tools | `session/extensions/{list,add,remove}`, `tools/{list,call}`, `resources/read` | per-chat tool/extension editing; deterministic tool calls (file fetch, My Day); MCP-App templates |
| config | `config/{read,read-all,upsert,remove}`, `config/extensions/{list,add,set-enabled}` | the goose config editor (incl. secrets) and extension toggles |
| sources | `sources/{list,create,update,delete}` | projects and skills |
| recipes & schedules | `recipes/{list,save,delete,schedule}`, `schedules/{list,update,pause,unpause,run-now,delete}` | the recipe library and the scheduler UI |
| providers | `providers/list`, `providers/inventory/refresh`, `providers/config/read`, `providers/supported-models/list` | provider inventory and model pickers |
| dictation | `dictation/{config,transcribe}` | server-side STT |
| context | `context/report` | the context donut |

Two details worth keeping: `schedules/{pause,unpause,run-now,delete}` is the only **dynamically
built** method (`format!` at `unstable.rs:1085`), and `recipes/schedule`'s param is
`cron_schedule` in **snake_case** while everything around it is camelCase (`unstable.rs:585`) —
a misspelt param is silently dropped, never rejected.

## 2. `_meta` and the custom notification surface

`_meta` is where most of the private protocol actually lives. Written by us:

- **initialize**: `_meta.goose.customNotifications`, `.recipeParameterRequests`,
  `.toolCallLabelEnrichment`, `.mcpHostCapabilities.extensions["io.modelcontextprotocol/ui"]`.
  The last one is a hard gate: without it goose strips `_meta.goose.mcpApp` and every MCP app
  degrades to a plain tool chip.
- **session/new**: `_meta.client` (types the session as `User`, so Desktop/CLI list it),
  `_meta.projectId` (persisted at creation), `_meta.recipeId`, `_meta.hidden`, and
  `_meta.tags {grouse.project, grouse.mode}`. Tags are sent only after a strict-subset filter
  probe proves support; unknown support preserves the legacy `projectId` path. With the native
  project-memory setting enabled and tags proven, the project-chat path writes only the
  `grouse.project` tag and omits `projectId`, avoiding Goose's legacy project-instruction
  injection. `project-index.json` is only a compatibility/version hint, not authority for
  association or fan-out; the owning server must confirm the tag association. Pre-existing
  legacy-project chats are not implicitly migrated. Internal assistant/thread sessions retain
  the legacy `projectId` path.
- **session/load**: `_meta.replayTail`; and we read `_meta.replaySkipped` off the reply.
- **session/list**: `_meta.types` and `_meta.tags` as filters; per row we read `_meta.projectId`,
  `.lastMessageAt`, `.lastMessageSnippet`, `.messageCount`, `.model`, `.hasRecipe`, `.archivedAt`,
  and `_meta.tags["grouse.project"]`.
- **Grouse metadata mutation**: grouse-tools provides `session_tag_set` and `session_tag_delete`
  for `grouse.*` keys in Goose's `session_tags` table. Project records use `project_records` in
  the same Goose sessions database. This is a Grouse compatibility layer, not standard ACP.

Read off traffic:

- `ContentChunk._meta.goose.created` — the only clock a transcript row has.
- `ToolCall/_Update._meta.goose.toolCall.toolName`, `.mcpApp`.
- `ToolCallUpdate._meta.toolNotification{type:live_output}` and
  `{type:message, logger:"subagent:", …}` — the only view of a subagent's child calls, because
  goose keeps subagent sessions out of ACP entirely.
- `SessionInfoUpdate._meta.goose.activeRunId` — three states, and `null` is our primary
  end-of-turn signal.
- Parked-reply correlation from `_meta.requestId`/`_meta.id`.

Custom notifications, via `_goose/unstable/session/update` (a notification, so it is not even in
the request table): `status_message` (compaction spinner), `usage_update` (camelCase
`contextLimit`/`accumulatedCost`), `message_usage` (per-message tok/s and cost). None of the three
is a `SessionUpdate` variant in schema 1.5.0.

One SDK flag is unstable and load-bearing for a feature: `unstable_elicitation`
(`core/grouse-core/Cargo.toml:17`), used for `elicitation/create` and recipe parameter forms.
Declining falls back cleanly.

## 3. Assumptions ACP does not guarantee

Four of these are load-bearing for basic chat correctness, not polish:

1. **The `session/prompt` response means the turn is over.** (`session/params.rs:311`,
   `lib.rs:3388`.) ACP never says the response is the last thing on the stream. A chunk arriving
   after it lands in a sealed store.
2. **Two independent end signals exist and either is sufficient, in either order** — the
   `activeRunId: null` notification, then the response (`lib.rs:3397`).
3. **A replayed `session/load` is turn-aligned** (`session/replay.rs:14`), so a tail window ends
   on a message boundary we can merge.
4. **There is no backwards cursor**: paging backwards is re-issuing `session/load` with a longer
   trailing window and dropping the overlap by item id (`paging.rs:97`).
5. A replay window is fully delivered before the load reply, and `replaySkipped` is the only
   completion signal.
6. The agent needs no authentication; `authenticate` is never called, and the `initialize` reply
   is **discarded** (`wire/handshake.rs:23`) — no version or capability negotiation at all.
7. `session/list` rows carry per-row `_meta` and the typed `SessionInfo` preserves it.
8. `_meta.hidden` is server-enforced (we write it, never read it back).
9. A 30 s ceiling suffices for every control RPC; `prompt`/`load` are unbounded.
10. Session ids are ours to rewrite — `roam:<label>:<id>` (`roam.rs:710`), though ACP treats a
    `SessionId` as an opaque agent-issued handle.

## 4. What is actually patched (the fork)

Source: `services/llm/goose-patches/README.md`, verified against the binary in
`services/quadlets/goose.container` (`/mnt/data/build/goose-soft-enable`, built at `a1f1af857`).

- **P2a–P2d + P3 + `adfb4e4ee` — the thinking-effort ladder.** This is the one patch group grouse
  sees: the declared `reasoning` on a model reaching `ModelConfig`, the declaration beating the
  canonical-name guard, the request actually carrying `reasoning_effort`, `off`→`none` /
  `max`→`xhigh` instead of the nearest heuristics, and the ACP `configOptions` menu built from the
  normalised config. Without these, both clients' effort pickers lie (the menu once offered
  `["off"]` while the wire sent `medium`).
- **Tool deferral ("soft enable")** — server-side only; no grouse code depends on it.
- **P1 memory-order, C1 hints** — prompt-cache hygiene; grouse benefits, cannot observe.
- **C2/C3 deps** — security only. `commandcode-off.patch` is **not applied**.
- `serve --roam` is stock 1.59 and also **not used in the container**: roam is the host's
  `goose roam share` (`host/systemd/user/goose-roam.service`). The quadlet's "Carries:
  session/conversation/append, fs/list_directory" comment is **stale** — neither method exists in
  1.59 and nothing calls them.

Server config grouse reads remotely: `GROUSE_ADVISOR_PROVIDER` and `GROUSE_ADVISOR_MODEL` (both
set: `opencode_go` / `mimo-v2.6-pro`). **`GROUSE_ADVISOR_RULES` is set nowhere**, so reviews run
with no operator rules — per-project `.grouse/ADVISOR.md` is the only priority channel live today.

## 5. Client-side: nothing talks to the server, everything depends on the private surface

Both clients are clean on the important question: **no client holds a socket to goose.**
Android has no HTTP/WS client at all (the declared `okhttp` is unused; the only sockets are
`content://` SAF and `file:///android_asset/`), and the desktop's `Qt6::Network` is linked only
for a loopback `QTcpServer` serving MCP-App pages. The single wire path is the core: uniffi on
Android, the dlopen'd C ABI (`GROUSE_ABI_VERSION` 22, 112 required symbols, hard-refused on
mismatch) on the desktop.

What would disappear with the private surface: the whole ABI-22 C surface; the whole uniffi
`Core`/`GrouseUnstable` API; recipes/schedules/sources/config editors; MCP Apps rendering; push
(push is grouse-only — goose has no push concept, and the clients publish
`GROUSE_PUSH_ENDPOINT[_DESKTOP]` into goose's config for the operator's notifier to read); modes
and project filing; steering; My Day; the thread timeline; the dev advisor; and `roam:` ids.

## 6. The assistant stack

The largest non-ACP surface in the product, and it is not a protocol at all: it is a set of
**agreements** between the core, four operator-built MCP servers, a notifier and four scheduled
recipes. None of it exists in stock goose, and almost all of it fails *silently*.

### 6.0 The boundary switch

The boundary has three switches: **`Core::set_features`** (the master), **`Core::set_grouse_tools`**
(the versioned MCP contract: files, push and client-initiated tool calls), and
**`Core::set_assistant_stack`** (My Day/threads, which also requires the first two). The advisor,
run labels and notifications use their existing switches ANDed with the master. OFF is a plain
goose client: the core refuses the extra calls, `session/new` writes no `grouse.*` tag, and the
clients hide the entry points. The Grouse-tools switch is client-local; it does not edit Goose's
global extension config or disable tools for other clients or scheduled recipes.

Deliberately **not** gated by it, because stock goose provides them: ACP, the 45
`_goose/unstable/*` methods (§1), recipes, schedules, sources, projects, provider config, MCP
Apps, roam, and dictation. The boundary is "what goose cannot do", not "what is not ACP".

**The server side has its own home now.** Everything in §6 that runs *on the server* — files,
notify, identity, prepared send and the state proxy — ships as ONE installable Goose extension in
[`server/grouse-tools/`](../server/grouse-tools/), with stdio and Streamable-HTTP transports and
one namespace (`grouse-tools__*`). Settings installs stdio on the connected server or shows HTTP
instructions. New calls use the canonical pair first; only an explicit unknown-tool answer permits
one retry with the complete legacy pair, cached per endpoint and tool group. The normative
ownership/version/install rules are in
[`docs/GROUSE_TOOLS_CONTRACT.md`](GROUSE_TOOLS_CONTRACT.md). The assistant's *recipes* are still
files Goose runs; `assistant-state` itself stays a separate store behind the proxy.

### 6.1 What it needs on the server

| dependency | kind | configured at | breaks without it |
|---|---|---|---|
| `assistant-state` (MCP, bearer) | backend store behind grouse-tools | `ASSISTANT_STATE_URL` / `ASSISTANT_STATE_TOKEN` in the grouse-tools environment; recipes | My Day entirely (items, tasks, thread map); briefing/reconcile lose all memory of open loops |
| `grouse-tools` (one extension, one namespace) | `server/grouse-tools/`, same release as the clients | stdio extension-add or one `streamable_http` block at `http://grouse-tools:8770/mcp` | file up/down, push, `thread_note`, My Day/threads, prepared send, compaction housekeeping |
| `nextcloud_mcp` | operator wrapper | `config.yaml:274` | mail/calendar legs of morning and reconcile |
| `k_ir` | operator-built | `config.yaml:184-217` | reconcile's mail sweep, every evidence lookup, the `now()` clock |
| `google_calendar_mcp`, `beeper_mcp`, `hass-guard`, `assistant-monitor` | operator-built | `config.yaml:246,354,370`; per-recipe blocks | one content leg each; assistant-monitor's `record_health` and the in-chat dashboard |
| goose **scheduler** platform extension | upstream goose | `config.yaml:347`; jobs in `goose/data/goose/schedule.json` | no scheduled runs at all |

Client-visible surface needs `grouse-tools` (with its assistant-state backend for My Day), the
scheduler and the conventions below; the rest feeds the jobs' *content*. Older clients still need
their legacy blocks, including Nextcloud for the retired direct prepared-send path, until the
fleet has moved to the versioned server operation.

### 6.2 The names it hardcodes

Goose derives a tool prefix from the extension block's **`name:`**. The canonical block is
`grouse-tools`, so client-feature calls use `grouse-tools__{attachment_begin,attachment_chunk,
attachment_commit,attachment_read,thread_note,state_items,task_list,state_sensitivity,
state_sensitivity_preview,thread_timeline,state_verdict,state_snooze,state_answer,state_prepared,
state_react,thread_sessions,thread_link,state_item_put,state_prepared_send,grouse_tools_info}`.
The complete inventory and argument shapes live in
[`server/grouse-tools/docs/TOOLS.md`](../server/grouse-tools/docs/TOOLS.md); legacy names are a
migration fallback only, never a second current contract.

**Renaming a config block breaks every call to it, with no error to the caller.** The arg names
are not uniform either: `state_react(item_id, …)` but `state_snooze(id, …)` and
`thread_link(thread, session_id, session_name)`. The canonical mapping in
`core/grouse-core/src/grouse_tools.rs` changes `extensionName` and the tool-name prefix together.

Threads are the most coupled idea in the product:

- a **label slug** computed in three places that must agree — `normalise_label`
  (`goose-notify`), `normalise_thread` (`assistant-state/store.py`) and `thread_title`
  (`tasks.rs:581`);
- the note key `thread:<label>`, written into the conversation by a *relay* that dedupes by
  searching history for that key — the dedupe is a text search, not a column;
- the title `Thread: <Label>`, and the map `thread_sessions` (`{label: session_id}`, schema v6);
- the literal session title **`Assistant`** for the assistant thread — id-independent on purpose,
  because ids go stale;
- the project slug `assistant`, written *twice* (`_meta.projectId` and
  `_meta.tags["grouse.project"]`) because goose is retiring the column, and filtered out of every
  list (`session/translate.rs:405`) so "not in the list" never means "deleted".

Push is its own convention: envelope `{type, session, text}`, `type ∈ turn | task | tasks`,
anything else degrading to `briefing` — so a typo is a silently wrong tap destination, not an
error. The destination is a goose **config key** the clients write: `GROUSE_PUSH_ENDPOINT`
(Android) / `GROUSE_PUSH_ENDPOINT_DESKTOP` (desktop), read by the operator's notifier and never
by goose.

### 6.3 The goose behaviour it leans on

- **`tools/call` is refused outside `auto` mode**, so every client-side tool call runs on a
  hidden session in `auto` (`tasks.rs:6-19`, `hidden.rs` for file fetch). `_meta.hidden` is what
  keeps it out of the lists.
- **`mcpServers: []` means "the server's own configured extensions"**, not "none" — which is why
  a hidden session inherits `assistantstate` at all.
- **`session/list` is a 50-row page, excludes 0-message sessions, and hides
  hidden/subagent/scheduled rows** — so a just-minted thread chat is *unfindable*, and the map is
  the only way back in. `purge_sessions` reads `sessions.db` directly for the same reason.
- **The extension set is frozen at session creation**; `available_tools` is an allowlist inside a
  file in the agent's own writable mount (a policy, not a boundary); and a name that is not in it
  is not an error — the tool simply does not exist for that session.
- **`system_prompt_extras` is keyed and REPLACES on reuse.** The thread-context block's "today's
  rows, not a copy per open" property rests entirely on `IndexMap::insert` in the server.

### 6.4 Failure modes that do not raise

- `thread_note` failures are an `eprintln`; the chat opens context-less and nothing retries until
  the next open (`my_day.rs:283`).
- A failed My Day section is a **successful** envelope carrying an empty array plus
  `errors.open`; a UI that ignores `errors` reads "nothing is open".
- A failed `thread_link` leaves the map empty, and the next refresh treats "no map entry" as
  "needs a chat" → a second conversation for the same label (measured 2026-11-01: two
  "Thread: Global entry" chats).
- In-band tool errors (text in `content`, `isError` unset) are reported as
  `unexpected payload`, losing the server's actual reason.
- The notes name tools **in prose** (`state_items(thread="…")`, `state_item(<id>)`), so a rename
  makes the thread's own instructions lie to the model, checked nowhere.

### 6.5 Client-side heuristics fed by server state

- **Briefing health** is a hardcoded guess: hourly 07:00–22:00, 90 min healthy / 180 min late
  (Android, twice). Change the cron and the dot goes red.
- `"About item <id> (<title>): "` is a prompt convention invented in the clients; it only works
  if the model can `state_*` that id.
- The desktop branches on `"Turn"` / `"Tasks"` — serde's default variant spelling, not a wire
  contract.
- Label prettifying (`-`/`_` → space, capitalise) is reimplemented in both clients *and* the
  core; `Thread: ` title generation is duplicated in `myday.cpp` with no production caller.
- Android writes `ASSISTANT_ENABLED` into goose's config; **no reader for it was found**.
- **Desktop's known-label thread path skips `open_thread`** (`manager.cpp:1021`), so those chats
  never get the context notes — the bug Android documented and fixed. `docs/PARITY.md:223`
  nonetheless records `ui.my-day-thread-chat` as yes/yes.

### 6.6 Defects the audit turned up

- Global `k_ir` allowlist names **`list_sources`** and **`coverage`** — neither is a tool at K_ir
  HEAD (it is `sources`; `coverage` is a field) — and omits `similar_to`, `sql`, `sources`.
- Global `assistant-state` allowlist names **`state_thread`** (the tool is `state_threads`) and
  omits `state_observe`/`state_rank`, which the recipes declare for themselves.
- **`task_react` is wired in neither client** — the store's only learning signal, plumbing present
  in both, zero callers.
- Android-only: area timeline, sensitivity knob, voice, push reply/mark-read, assistant-thread
  create/heal, briefing dot. Desktop-only: nothing.
- `GROUSE_ADVISOR_RULES` is unset (§4), so advisor reviews carry no operator rules.

## 7. Where to look first if this ever needs to shrink

Not a plan, just the ordering the audit suggests:

1. **The four load-bearing assumptions (§3)** — anyone else's ACP agent would break them, and they
   are cheap to defend: treat a late chunk as part of the turn, accept either end signal, and
   don't assume replay boundaries.
2. **`initialize` is discarded** — no version negotiation, no `authMethods`, no `loadSession`
   check. One field read would turn today's silent assumptions into a refusal.
3. **Tags are frozen at creation** (`session/params.rs:204`): `grouse.mode` cannot be changed
   after `session/new` because goose has no mutation method. Modes are therefore a creation-time
   property, which is why "make this chat dev" is a client-side idea with no wire path. Upstream
   #13173 is the one to watch.
4. **Schema 1.5.0 vs 1.9.1** — bumping the SDK would give `session/delete`, `Notice`,
   `CompactionUpdate` as *standard* instead of hand-rolled/custom. Nothing blocks it but the
   uniffi/C-ABI regeneration.
