# grouse-tools tool reference

Canonical presentation is always **`grouse-tools__<tool>`**. The ownership, version handshake,
legacy migration, and release rules are in
[`docs/GROUSE_TOOLS_CONTRACT.md`](../../../docs/GROUSE_TOOLS_CONTRACT.md). This file records shapes
and invariants; `tests/test_contract.py` and `tests/test_prepared_send.py` pin the behavior.

## Identity

| tool | arguments | result |
|---|---|---|
| `grouse_tools_info` | none | JSON `{name, version, contractVersion, capabilities, stateToolCount, transports}` |

MCP `initialize` also returns `serverInfo.version` and
`_meta.grouse.{contractVersion,capabilities}`. Clients verify this before using a versioned
capability. `VERSION` is the monorepo release; `CONTRACT_VERSION` changes only for an incompatible
tool-contract change.

## Files

| tool | arguments | notes |
|---|---|---|
| `attachment_begin` | `name`, `mime`, `size` | opens an upload; returns `uploadId` |
| `attachment_chunk` | `uploadId`, `offset`, `data` (base64) | `offset` must equal bytes already received; a mismatch is refused |
| `attachment_commit` | `uploadId` | returns `{name, mime, bytes, path, sha256}`; the prompt carries a `resource_link`, never the bytes |
| `attachment_share` | `path`, `name?`, `mime?` | model-invoked; client recognizes the call and fetches with `attachment_read` in 512 KiB windows; path must be in the store or `ATTACHMENTS_IMPORT_ROOTS` |
| `attachment_read` | `path`, `offset?`, `length?` | store-only, never an arbitrary path; returns `offset`, `total`, base64 `data` |
| `attachment_list` | — | lists files in the store |
| `attachment_extract` | `path`, `offset?`, `maxChars?` | text extraction for PDF/DOCX/XLSX/text; returns a bounded window |
| `describe_image` | `image`, `question?` | `image` is a data URL, bare base64, HTTP(S) URL, or readable path; one optional vision call |

Invariant: the transcript carries a reference (`name`, `mime`, `bytes`, `path`, `sha256`), never a
blob. A blob in a tool result is persisted in `sessions.db`, replayed, and sent back to the model.

## Notify and housekeeping

| tool | arguments | notes |
|---|---|---|
| `notify` | `text`, `target?` (`thread`/`tasks`) | posts `{type, session, text}` to the live UnifiedPush endpoint; `tasks` opens My Day |
| `thread_note` | `thread`, `text`, `key?`, `once?` | appends one line into that thread's conversation; `key` dedupes by searching history for the key |
| `compact_thread` | — | compacts the Assistant thread at most once per local day |
| `tidy_sessions` | `keep?` | archives finished scheduled-job sessions |
| `purge_sessions` | `older_than_days?` | deletes finished machine-created sessions within strict type/age guards |
| `now` | — | local clock and overnight cutoff for scheduled recipes |

The endpoint is learned and left at `POST /push-endpoint`; `GOOSE_PUSH_ENDPOINT` is bootstrap only.
Thread labels are normalized to lowercase slugs because the map, note key, and title must agree.

## Ask

| tool | arguments | notes |
|---|---|---|
| `ask_user` | `question`, `options` (2–5 `{label, description?}`), optional `header` | MCP form elicitation with one titled `oneOf` string property `choice`; returns the chosen label, declined/cancelled, or an error |

`readOnlyHint` is true. The call's `_meta.agent-tool-call-request-id` is echoed on the elicitation
request. HTTP answers that call with request-scoped SSE; stdio reads the answer on a worker thread.
The client must negotiate legacy MCP `2025-11-25` and advertise form elicitation. Option
descriptions are appended to titles because Goose's typed schema keeps only `const` and `title`.

## State (proxied)

`ASSISTANT_STATE_URL` enables discovery. The proxy forwards the upstream schema and arguments
unchanged and advertises the discovered set on the next `tools/list`. Local names and
`state_prepared_send` are reserved and cannot be shadowed by an upstream tool.

Every tool required by the native client is part of the versioned contract:

| tool | arguments |
|---|---|
| `state_items` | `state?`, `thread?`, `limit?` |
| `state_item` | `id` |
| `state_item_put` | `title`, `detail?` |
| `state_verdict` | `id`, `verdict`, `resolution` |
| `state_snooze` | `id`, `until`, `reason` |
| `state_answer` | `id`, `option` |
| `state_prepared` | `id`, `content`, `verdict`, `error?` |
| `state_react` | `item_id`, `reaction` |
| `state_sensitivity` | `level?` |
| `state_sensitivity_preview` | `days?` |
| `task_list` | `state?`, `thread?`, `limit?` |
| `thread_sessions` | — |
| `thread_link` | `thread`, `session_id`, `session_name` |
| `thread_timeline` | `thread`, `limit?` |

Other upstream tools used by scheduled recipes (`state_context`, `state_observe`, `state_rank`,
`task_start`, `task_update`, watches, beliefs, and similar) are discovered and proxied too, but are
backend capabilities rather than additional native-client requirements. Argument spelling is the
store's own: notably `state_react(item_id, …)` versus `state_snooze(id, …)`.

Unset or unreachable state means no state tools are advertised; local file/notify/ask/identity
tools continue to work.

## Prepared send

| tool | arguments | notes |
|---|---|---|
| `state_prepared_send` | `id`, `content`, `to`, `cc` | the only client-supplied values; no other properties are accepted |

The operation is advertised only when assistant-state exposes `state_prepared` and an ACP secret is
configured. It then:

1. asks `state_prepared(verdict="send")` for the exact hash and revalidates freshness;
2. requires `extensionName=nextcloud` and `name=nextcloud__nc_mail_send_message`;
3. allows only `account_id`, `to`, `cc`, `subject`, `body`, `is_html`, `references`;
4. schema-checks recipient entries and requires exact To/Cc equality with the confirmation;
5. executes that one action through Goose ACP on a hidden `auto` session and records `sent` or a
   definite `send_failed`.

No Nextcloud credential is copied into grouse-tools. A transport loss after the send request is
`UnknownSendOutcome`: the row is left in its bounded `sending` state and the caller is told to
**check Sent before trying again**. It is not reported as a definite failure and never automatically
retried. `GOOSE_WORKING_DIR` overrides the hidden session's default `/workspace`.

## Projects

These tools are project-scoped and do not use the session working directory. The canonical ACP
names are `grouse-tools__project_memory_read`, `grouse-tools__project_memory_update`,
`grouse-tools__project_instructions_read`, and `grouse-tools__project_instructions_update`.

| tool | arguments | result |
|---|---|---|
| `project_memory_read` | `projectId`, `key` | `{projectId, key, found, value, version, updatedAt}` |
| `project_memory_update` | `projectId`, `key`, `value`, optional `expectedVersion` | the updated memory record |
| `project_instructions_read` | `projectId` | `{projectId, found, content, version, updatedAt}` |
| `project_instructions_update` | `projectId`, `content`, optional `expectedVersion` | the updated instruction record |
| `session_tag_set` | `sessionId`, `key`, `value` | the stored Grouse-owned tag |
| `session_tag_delete` | `sessionId`, `key` | deletion confirmation |

A missing row returns `found: false` with null value/version/timestamp fields. Updates are
upserts; `expectedVersion` is optional compare-and-swap, with zero meaning "must not exist yet".
A conflict returns an error containing the current version. Values and instruction content are
limited to 64 KiB each. Project IDs and keys are validated, and every operation checks the
server-side project gate and allowlist (empty denies all; `*` allows all).

The project gate defaults to `0` (off); set `GROUSE_PROJECTS_ENABLED=1` to enable it. When set to
`0`, these tools are hidden and direct calls are rejected.
`GROUSE_PROJECTS_ALLOWLIST` is a comma-separated project ID allowlist; empty fails closed, and
`*` explicitly allows all projects for a single-user deployment. Project records and session tags
default to `GOOSE_SESSIONS_DB`; `GROUSE_PROJECT_DB` is an explicit override for isolated tests and
migrations. Metadata keys must use the `grouse.` namespace, values are limited to 1024 bytes, and
mutations use a transaction with read-back verification. For `grouse.project`, set and delete also
clear Goose's legacy `project_id` atomically; legacy project association is not supported. These
are new capabilities with no legacy alternate.

## Namespace and legacy migration

New calls carry `extensionName: "grouse-tools"` and `name: "grouse-tools__<tool>"` together. Only
an explicit unknown-tool answer permits one retry with the complete legacy pair
(`Attachments`/`attachments__*`, `Notify`/`notify__*`, `Assistant State`/`assistantstate__*`),
cached per endpoint and tool group after a non-error result. Timeouts, permission failures, real
tool errors, and ambiguous outcomes are never retried. `grouse_tools_info` and
`state_prepared_send` have no legacy alternate.
