# Grouse ↔ grouse-tools contract

Normative owner for the client/server boundary, tool namespace, compatibility, installation,
settings gates, and shared release process. Implementation lives in `core/grouse-core/src/grouse_tools.rs`
and `server/grouse-tools/`; this document states the rules those files must preserve.

## 1. Ownership

| Owner | Property |
|---|---|
| **Grouse clients and `grouse-core`** | ACP sessions and transcripts; native Android/desktop UI; client caches; settings and feature gates; the stdio install action and HTTP instructions; canonical tool-call construction and legacy fallback; the client release handshake. |
| **`server/grouse-tools`** | The Grouse-owned MCP schema and tool names; stdio and Streamable-HTTP transports; attachment upload/download/store handling; notify and `ask_user`; project memory/instruction storage and tools; the assistant-state proxy; prepared-send validation and execution; its Python wheel, container image, environment, and server tests. |
| **Backend services** | `assistant-state` owns its SQLite schema and board semantics. Nextcloud owns mail and its credentials. K_ir, calendar, home automation, and other integrations own their stores and auth. They are **not** folded into this package and are not renamed by it. |
| **Goose** | The ACP server, session/extension configuration, model choice, inference, and the global extension catalog. Neither Grouse nor grouse-tools owns those. |

The client sees one Grouse-owned namespace, **`grouse-tools__*`**. A backend integration used
inside grouse-tools is an implementation detail, not a second client-facing namespace. In
particular, the client no longer calls `nextcloud__nc_mail_send_message` directly.

This package does not absorb every MCP server a user may install. It contains every MCP tool
required by Grouse's own client features, plus the model/recipe tools listed in
[`server/grouse-tools/docs/TOOLS.md`](../server/grouse-tools/docs/TOOLS.md).

## 2. Versions and releases

- Root **`VERSION`** is the single release source. It is a full `MAJOR.MINOR.PATCH` version.
  Android and macOS read it directly; desktop, the Rust client handshake, the Python package and
  the standalone installer use generated copies checked by `python3 scripts/sync-version.py --check`.
  Desktop's copy exists because Flatpak builds `clients/desktop` as an isolated module source.
- A release tag is **`v` + that exact version**. One tag builds the APK, Flatpak, grouse-tools
  wheel, and grouse-tools container archive. The one-click stdio install pins the same tag and
  `server/grouse-tools` subdirectory; it never floats `main`. Android's `versionCode` is a separate
  monotonic build number and must still increase for every sideloaded APK.
- **`CONTRACT_VERSION` is separate and currently `1`.** It changes when tool names, argument or
  result semantics, or required capabilities change incompatibly. A normal release does not bump it.
- MCP `initialize` returns `serverInfo.version` (the release) and
  `_meta.grouse.{contractVersion,capabilities}`. The `grouse_tools_info` tool returns the same
  release/contract data plus the current capability groups and supported transports.
- A client must verify that handshake **before using a versioned capability**. Prepared send does
  this on every invocation. An old or incapable server fails closed with an upgrade message; the
  client does not substitute an older, different operation.

## 3. Namespace and compatibility

New calls use the complete pair:

```json
{
  "extensionName": "grouse-tools",
  "name": "grouse-tools__state_items",
  "arguments": {}
}
```

`extensionName` and the prefix in `name` are changed **together**. For migration only, an explicit
`unknown tool` or `tool not found` answer may retry once with the complete legacy pair:
`Attachments`/`attachments__*`, `Notify`/`notify__*`, or
`Assistant State`/`assistantstate__*`.

The selected pair is cached per **endpoint + tool group**, never globally across main and Roam.
Only a non-error result is cached. Timeouts, permission failures, session failures, real tool
errors, and ambiguous outcomes are never retried. Capabilities introduced by the versioned
contract (`grouse_tools_info`, `state_prepared_send`) have no legacy alternate.

Goose freezes a session's extension list at creation. After installing or changing the server,
open a **new chat**. Each Roam peer has its own Goose server, extension catalog, package version,
and tool cache; a main-server result says nothing about a peer.

## 4. Client-required tool inventory

The canonical names below are the client-feature contract. Legacy names exist only for the
migration in §3. Additional model/recipe tools and deployment-dependent proxied state tools are
listed in `server/grouse-tools/docs/TOOLS.md`.

| Capability | Canonical tools |
|---|---|
| Identity | `grouse_tools_info` |
| File transfer | `attachment_begin`, `attachment_chunk`, `attachment_commit`, `attachment_read` |
| Model-invoked files | `attachment_share`, `attachment_list`, `attachment_extract`, `describe_image` |
| Notifications and threads | `thread_note` (client-invoked); `notify`, `compact_thread`, `tidy_sessions`, `purge_sessions`, `now` (model/recipe-invoked) |
| Clarification | `ask_user` (model-invoked, MCP form elicitation) |
| My Day and threads | `state_items`, `task_list`, `state_sensitivity`, `state_sensitivity_preview`, `thread_timeline`, `state_verdict`, `state_snooze`, `state_answer`, `state_prepared`, `state_react`, `thread_sessions`, `thread_link`, `state_item_put` |
| Prepared send | `state_prepared_send` |
| Projects | `project_memory_read`, `project_memory_update`, `project_instructions_read`, `project_instructions_update`, `session_tag_set`, `session_tag_delete` (no legacy alternate) |

`attachment_share` is recognized by its suffix when it arrives as a model tool call; the client
then uses canonical `attachment_read` to fetch bytes. `ask_user` and `notify` are model-invoked,
not deterministic client calls.

Hidden deterministic file-download sessions are created with `_meta.enabledExtensions` containing
the chat's canonical `grouse-tools` extension object. They must not inherit the server's global
legacy `Attachments` defaults: the visible chat's extension lease, not the global catalog, defines
the download session's tool namespace and path namespace.

## 5. Settings gates

There are four distinct switches:

1. **Grouse features** — the master boundary between a plain Goose client and Grouse.
2. **Grouse tools** — the versioned MCP contract: file transfer, push, My Day/threads, and
   client-initiated contract calls.
3. **Assistant** — the My Day/threads product surface, which also requires switches 1 and 2.
4. **Project memory and instructions** — the additional project-ID-scoped store and its
   instruction injection, which also requires switches 1 and 2. It defaults OFF so existing
   Goose projects keep their legacy behavior.

The first three default ON for upgrade compatibility. Turning Grouse tools OFF:

- refuses client-initiated contract calls and file upload/download with an explicit error;
- never sends a message while silently dropping its attachments;
- unregisters push and suppresses endpoint publication and push handling;
- hides attachment and My Day/Assistant entry points and refuses to paint the My Day cache.

This is a **client-local gate**. It does not uninstall the extension, edit Goose's global config,
or disable model-invoked tools for other clients or scheduled recipes. Those are controlled in
Goose's global/per-session Tools settings. Generic ACP elicitation and recipe-parameter forms are
not disabled by this switch.

### Project capabilities

Project memory and instructions are an additional capability group, not a replacement for Goose's
global memory. They use explicit project IDs rather than working directories. Grouse-owned session
tags and project records are stored in Goose's sessions database; grouse-tools provides the
transactional `session_tag_set` / `session_tag_delete` mutation surface until Goose exposes its own.
`GOOSE_SESSIONS_DB` selects that database, while `GROUSE_PROJECT_DB` remains an explicit override for
isolated tests and migrations. The server exposes `GROUSE_PROJECTS_ENABLED` as a feature gate
(default `0`, off; set `1` to enable) and `GROUSE_PROJECTS_ALLOWLIST` as a server-side authorization
boundary; an empty allowlist fails closed, while `*` explicitly opts into the single-user allow-all
deployment.

The native Android and desktop **Project memory and instructions** settings provide the client
gate (default OFF) and are pushed to both Core and the unstable tool caller. Grouse projects are
always tag-only: `grouse.project` is written only after the endpoint proves filtered tag support,
and project creation or filing fails closed otherwise. Legacy `projectId` is never emitted or
trusted. Read-only project grouping uses fresh filtered session-list claims even when the memory
editor is off; `project-index.json` is only a compatibility/version hint, never authority for
authorization or fan-out. Saving instructions fans out only to sessions whose association the
owning server confirms; an ignored filter or an unconfirmed row refuses the write. The keyed
prompt extra identifies the project chat and includes its display name, project ID, instructions
when enabled, and a pointer to `grouse-tools__project_memory_read` for on-demand project-memory
access. The pointer is applied even when instruction injection is off; memory content itself is not
auto-loaded by this append. `session_tag_set` and
`session_tag_delete` clear Goose's legacy `project_id` in the same transaction for `grouse.project`.
`expectedVersion` is optional for compatibility: updates supply it for compare-and-swap when a
version is known, while an omitted version deliberately permits last-write-wins rather than
inventing a concurrency guarantee.

## 6. Installation

### StdIO — one click on the connected server

Settings → Grouse features → **Install grouse-tools** calls Goose's
`_goose/unstable/config/extensions/add` on the connected server. It installs one enabled extension
named `grouse-tools` with:

- command `/usr/bin/env`, args `uvx --from <pinned-git-spec> grouse-tools`;
- spec `git+https://github.com/ccgauvin94/grouse.git@v<VERSION>#subdirectory=server/grouse-tools`;
- the conventional `ASSISTANT_STATE_URL=http://assistant-state:8765` default, editable in the
  extension settings;
- `ASSISTANT_STATE_TOKEN` and `GOOSE_SERVER__SECRET_KEY` as secret env keys.

The server needs `uvx` on `PATH` and read access to GitHub. `/usr/bin/env` is used because the ACP
schema requires an absolute command and a bare `uvx` is not one. StdIO spawns one child per
session, so it is intended for a laptop or low-session-count server. File tools work with the
default paths; push/My Day need the backend environment described in `.env.example`.

### Streamable HTTP — one process for all sessions

Settings shows copyable instructions rather than pretending a phone can run the container. Build
`server/grouse-tools/Containerfile`, run it on a network Goose can reach, and configure one block:

```yaml
extensions:
  grouse-tools:
    type: streamable_http
    uri: http://grouse-tools:8770/mcp
    enabled: true
    timeout: 300
```

The URL must be reachable **from Goose**, not from the client device. See
`server/grouse-tools/.env.example` for attachments, ACP, assistant-state, and push configuration.
The server parses untrusted files; keep it on a trusted network or behind an authenticating proxy.
Restart Goose and open a new chat.

## 7. Prepared-send safety

Prepared send is deliberately narrow because it is non-idempotent:

1. The client supplies only `{id, content, to, cc}` — the exact prepared hash and the envelope the
   confirmation showed. It supplies no action, subject, body, account, or references.
2. grouse-tools asks `assistant-state` for that exact version's action and validates freshness.
3. It requires the exact `nextcloud__nc_mail_send_message` action, allows only `account_id`, `to`,
   `cc`, `subject`, `body`, `is_html`, and `references`, rejects every additional field (including
   Bcc/attachments), schema-checks recipients, and requires exact To/Cc equality with the
   confirmation.
4. It executes that one action through Goose's existing ACP connection on a hidden `auto` session.
   **No Nextcloud credential is copied into grouse-tools.**
5. A definite refusal/failure is reported as `send_failed`. A lost response after the send request
   is **unknown**, is not reported as a definite failure, and tells the user to **check Sent before
   trying again**. If the mail succeeds but the board update fails, the result says exactly that —
   never "Not sent". None of these paths automatically retries.

The old direct-client Nextcloud path is retired. Older clients still need their legacy Nextcloud
block until every client is upgraded; do not remove it during a mixed-version deployment.

## 8. Migration and non-goals

- A snapshot of `ccgauvin94/grouse-tools` lives under `server/grouse-tools/`; its original history
  remains in that repository and in the `archive/grouse-tools-history` branch. The separate
  repository can be archived after the monorepo release is deployed; this branch does not alter the
  live host or the old repository.
- Deploy server and clients as a coordinated release. Keep legacy blocks during a mixed fleet.
  Removing them is safe only after every client uses the canonical path and prepared send has
  moved to the versioned server operation.
- This does not move `assistant-state`'s database, create a generic Nextcloud proxy, add a new
  vector database, or implicitly index composer attachments as project knowledge. Project documents
  are a separate feature (grouse#179).

## 9. Verification

- `make -C server/grouse-tools test` — tool schemas, dynamic discovery, both transports, identity,
  and prepared-send allowlists/outcomes.
- `cargo test --locked` from `core/` — canonical/legacy pairs, no-retry rules, per-endpoint cache,
  settings gate, install payload, and prepared-send handshake.
- `python3 scripts/sync-version.py --check` — shared release consistency.
- `.github/workflows/grouse-tools.yml` and the matching job in `gate.yml` — source tests, packaged
  wheel smoke, and a real HTTP container smoke. `release.yml` publishes all four artifact families
  from the same tag.
