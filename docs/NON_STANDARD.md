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
| providers | `providers/list`, `providers/config/read`, `providers/supported-models/list` | provider inventory and model pickers |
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
  `_meta.tags {grouse.project, grouse.mode}`.
- **session/load**: `_meta.replayTail`; and we read `_meta.replaySkipped` off the reply.
- **session/list**: `_meta.types` and `_meta.tags` as filters; per row we read `_meta.projectId`,
  `.lastMessageAt`, `.lastMessageSnippet`, `.messageCount`, `.model`, `.hasRecipe`, `.archivedAt`,
  and `_meta.tags["grouse.project"]`.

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

## 6. Where to look first if this ever needs to shrink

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
