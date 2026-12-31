# grouse-tools

**One Goose extension for every Grouse-owned server capability.** Files, notifications,
`ask_user`, My Day/threads, identity, and the narrow prepared-send operation share one process and
one namespace: `grouse-tools__*`.

This directory is part of the [Grouse monorepo](../../README.md). The normative ownership,
versioning, compatibility, settings, and installation rules are in
[`docs/GROUSE_TOOLS_CONTRACT.md`](../../docs/GROUSE_TOOLS_CONTRACT.md); the per-tool shapes are in
[`docs/TOOLS.md`](docs/TOOLS.md).

```
  goose  ──MCP──▶  grouse-tools  ──┬── attachments (in-process)
   │                    │          ├── notify + ask_user (in-process)
   │                    │          ├── identity + prepared send (in-process)
   │                    │          └── state (proxy → assistant-state)
   └──── ACP (chat) ────┘
```

Third-party stores stay behind that front door. `assistant-state` keeps its database and Nextcloud
keeps mail and its credentials; Grouse clients do not call those integrations directly.

## Install

Use **Settings → Grouse features → Install grouse-tools** in Android or desktop.

- **StdIO (one click):** installs on the *connected* Goose server through its extension-add API.
  The command is `/usr/bin/env uvx`, pinned to the client's exact release tag and this
  subdirectory. The server needs `uvx` on `PATH` and access to GitHub. One child is spawned per
  session, so this is for a laptop or a small server.
- **Streamable HTTP (instructions in Settings):** one process for every session, recommended for a
  busy server. Build this directory's `Containerfile`, run it where Goose can reach it, and use
  `http://grouse-tools:8770/mcp` in one extension block named `grouse-tools`.

For a manual/deeplink install from this directory:

```sh
# Replace 0.4.0 with the root VERSION you are installing.
make deeplink-uvx SPEC='git+https://github.com/ccgauvin94/grouse.git@v0.4.0#subdirectory=server/grouse-tools'
make deeplink URL=http://grouse-tools:8770/mcp
```

The standalone `install.html` generates the same forms. Whichever transport you choose, enable the
extension and open a **new chat** — Goose freezes a session's extension list at creation.

## Transports

| | StdIO | Streamable HTTP |
|---|---|---|
| Entry point | `grouse-tools` / `run_stdio.py` | `grouse-tools-http` / `run_http.py` |
| Process model | one child **per session** | one process for every session |
| Best for | laptop/single user | a server with many live chats |
| Elicitation | worker thread keeps stdin open for the answer | request-scoped SSE stream |

Both call the same `handle()` and the same dynamic `tool_list()`; transport choice cannot change
the tool schema. `ask_user` needs the legacy `2025-11-25` MCP protocol and form-elicitation
capability. Option descriptions are folded into titles because Goose's typed schema keeps only
`const` and `title`.

## Capabilities

- **Identity:** `grouse_tools_info` reports the shared release version, independent contract
  version, current capabilities, and transports. MCP `initialize` carries the same handshake.
- **Files:** chunked upload, store-only download/share/list/extract, and optional vision.
- **Notify:** push, thread notes, compaction, session housekeeping, and the recipe clock.
- **Ask:** `ask_user`, a 2–5 option clarifying question rendered by the client.
- **State:** discovered assistant-state tools, including every tool required by My Day/threads.
  Discovery updates the *next* `tools/list`; it is not a stale import-time snapshot.
- **Prepared send:** `state_prepared_send` revalidates the exact prepared hash and confirmed To/Cc,
  allowlists the one mail action and its arguments, and executes it through Goose's existing ACP
  connection. No Nextcloud credential is copied here. An ambiguous outcome means **check Sent**,
  never an automatic retry.
- **Projects:** project-scoped memory and instruction read/update tools with versioned storage,
  independent of working directories. Global Goose memory remains a separate layer.
- **Session metadata:** `session_tag_set` and `session_tag_delete` mutate Grouse-owned `grouse.*`
  tags in Goose's sessions database with transaction and read-back verification. For
  `grouse.project`, they also clear Goose's legacy `project_id` in the same transaction; there is
  no legacy project fallback.

See [`docs/TOOLS.md`](docs/TOOLS.md) for the complete client-required inventory and argument shapes.

## Environment

See [`.env.example`](.env.example). In short:

- **Files:** `ATTACHMENTS_DIR`, `ATTACHMENTS_IMPORT_ROOTS`, optional `VISION_URL` /
  `VISION_MODEL` / `VISION_API_KEY`.
- **Notify:** `GOOSE_ACP_HOST` / `GOOSE_ACP_PORT` / `GOOSE_SERVER__SECRET_KEY`,
  `GOOSE_SESSIONS_DB`, and `GOOSE_PUSH_ENDPOINT` as bootstrap only. The live endpoint is learned
  over ACP.
- **State:** `ASSISTANT_STATE_URL` and `ASSISTANT_STATE_TOKEN`. Unset or unreachable means state
  tools are not advertised; local tools still work.
- **Prepared send:** the state operation plus ACP secret must both be present. `GOOSE_WORKING_DIR`
  overrides the hidden session's default `/workspace`.
- **Projects:** `GROUSE_PROJECTS_ENABLED` controls the server feature gate (default `0`, off; set
  `1` to enable). Project records default to `GOOSE_SESSIONS_DB`, so session tags and project
  records share Goose's database; `GROUSE_PROJECT_DB` is an explicit override for isolated tests
  and migrations. `GROUSE_PROJECTS_ALLOWLIST` is a comma-separated project-ID allowlist: empty
  denies every project, while `*` explicitly allows all for a single-user deployment.

The one-click install supplies the conventional `ASSISTANT_STATE_URL=http://assistant-state:8765`
and names the two secret keys above. Edit that URL for a different backend layout.

## Compatibility

New clients call `grouse-tools__*` first. Only an explicit unknown-tool answer permits one retry
with the complete legacy pair (`attachments__*`, `notify__*`, or `assistantstate__*`), cached per
endpoint and tool group. Real errors and ambiguous outcomes are never retried. New versioned
capabilities have no legacy fallback.

Keep legacy blocks during a mixed-version fleet. Older clients still use them, and older prepared
send still calls Nextcloud directly. Remove them only after every client has moved to the
versioned server operation.

## Develop and verify

```sh
make test                         # Python 3.12, stdlib unittest
uv build                          # wheel + sdist; version comes from ../../VERSION
podman build -t localhost/grouse-tools:latest -f Containerfile .
../../scripts/sync-version.py --check
```

From the monorepo root, `.github/workflows/grouse-tools.yml` also smoke-tests the packaged wheel
and a real HTTP container. `release.yml` builds the wheel and container archive from the same tag
as the Android APK and desktop Flatpak.

`vendor/` contains snapshots of implementations developed elsewhere. `scripts/sync-vendor.sh` is
the only sanctioned way to refresh them; review the resulting diff and rerun the full suite.

## License

AGPL-3.0-or-later, matching Grouse.
