# ADR: Portable ACP client with an optional Grouse rich layer

- **Status:** Proposed
- **Date:** 2026-12-28
- **Owners:** Grouse core, Android, desktop
- **Implementation status (2026-12-29):** L0 implemented and validated; later-layer acceptance criteria remain open

## Design decisions and evidence status

The decisions below—portable core, optional Goose/Grouse layers, server-owned synchronization, capability degradation, and non-goals—are recorded architecture decisions, not claims that every later layer is implemented. The L0 portable foundation is implemented and validated; [the roadmap](ROADMAP-1.0.md) owns the final review and validation evidence.

The completed two-client evidence covers server-owned session/transcript synchronization. Broader project-edit, My Day, thread-map, and sensitivity acceptance criteria remain later-layer work. The upgrade phases and acceptance criteria below remain the overall plan; no later-layer completion is implied.

## Context

Grouse currently has a rich native client, but its core is coupled to Goose-specific
`_goose/unstable/*` methods, `_meta` conventions, replay behavior, and session semantics.
That coupling makes it difficult to use the same client with another ACP server and makes
cross-client synchronization depend on client-local caches.

The goal is now two compatible products:

1. A portable, ACP-agnostic client that is as useful and polished as possible with any ACP
   server.
2. A seamless upgrade to the full Grouse experience when a Grouse-compatible server and
   grouse-tools are available.

This is not a request to rewrite the native clients or to create a second client. It is a
request to separate protocol capabilities cleanly while preserving the existing thin-client
architecture.

## Decision

Use three explicit layers, with one shared session/transcript pipeline and native UIs:

```text
Native Android / desktop / CLI
  -> portable ACP core
       -> Goose enrichment (optional, probed)
       -> Grouse rich layer (optional, probed)
```

### 1. Portable ACP core

The base layer uses standard ACP initialization, session lifecycle, prompt streaming,
permissions, config options, commands, cancellation, and usage updates. It must not require
`_goose/unstable/*`, Goose `_meta` fields, grouse-tools, or a Goose scheduler.

Keep the existing transport-independent session pipeline, transcript store, display gate,
reconnect policy, and native UI facades. Transport remains an implementation detail: WebSocket,
iroh byte streams, stdio, or another ACP framing can be substituted without forking client
logic.

The base item model must preserve unknown extension payloads as raw metadata and render them as
plain tool/content chips when no renderer is registered. A rich renderer is an optional
registration, not a protocol requirement.

### 2. Goose enrichment layer

Goose-specific behavior is an optional enrichment, not the base protocol:

- `_goose/unstable/*` methods and Goose `_meta` fields;
- replay tails, active-run IDs, custom notifications, resync probes, and Goose session tags;
- Goose project/mode metadata, MCP App enrichment, and Goose-specific tool notifications;
- Goose scheduling and recipe behavior.

These features are enabled only after a per-endpoint capability probe succeeds. A missing method
means “feature unavailable,” not “connection failed.” A timeout gets one bounded retry and then
disables that feature for the endpoint.

### 3. Grouse rich layer

The Grouse layer sits above Goose enrichment and includes the versioned grouse-tools contract,
My Day/threads, attachments, advisor and run-label helpers, push policy, and other Grouse-owned
product surfaces. It uses the existing `grouse_tools_info` handshake and the existing feature
gates. It must not become a requirement for basic ACP chat.

A grouse-tools scheduler or cron daemon is **not** part of this architecture. Goose's existing
scheduler remains the owner of scheduled work. Any future background job must be an explicitly
gated, server-owned Grouse feature with persistence, idempotency, leases, and restart recovery;
it must not be a client-spawned bootstrap daemon.

## Server-owned synchronization

Server state is authoritative for anything another client must observe:

- sessions, transcripts, and session metadata;
- projects and their instructions/documents;
- assistant-state items, tasks, thread maps, sensitivity, and prepared-send state;
- shared configuration and extension state.

Client-local stores are paint caches or device preferences, never synchronization authorities:

- transcript/tool/directory/My Day caches are marked with freshness and `cached` state;
- sidebars, scroll positions, pane widths, drafts, and feature toggles remain per-device;
- credentials, TLS settings, push endpoints, and Roam identity/trust anchors remain per-device
  and are never synchronized as project content;
- optimistic local edits must be reconciled by the next authoritative server reply.

Refresh follows the existing server-driven pattern: change notification or session probe,
debounced targeted refresh, then replay only when freshness requires it. There is no
client-to-client synchronization channel and no new vector database.

## Capability negotiation and graceful degradation

Parse and retain the ACP `InitializeResponse` instead of discarding it. Record protocol version,
agent information, session/prompt capabilities, authentication methods, and load/replay support.
Probe Goose and grouse-tools lazily per endpoint; never probe on the prompt hot path.

At minimum, the degradation matrix must cover:

| Missing capability | Base-client behavior |
|---|---|
| `loadSession` / history support | New sessions only; hide history/reload controls |
| `replayTail` / replay metadata | Full session load; no tail merge or `has_older` claim |
| `activeRunId` | Use prompt completion plus late-chunk tolerance; do not claim exact turn ownership |
| `session/info` | Use `session/list` cwd/metadata; disable resync probing |
| MCP App metadata | Render a plain tool chip |
| usage updates | Hide the context meter rather than inventing a value |
| `steer` or client `tools/call` | Hide steering, My Day, files, and other dependent controls |
| grouse-tools handshake or incompatible contract | Remain in portable ACP mode; fail closed for versioned operations |

Unknown tools and methods must not trigger legacy retries except for an explicit
`unknown tool` / `tool not found` response. Timeouts, permission failures, and ambiguous outcomes
never retry a different operation.

## Upgrade phases

1. **Inventory and tests.** Classify every method, `_meta` key, and assumption as portable,
   Goose enrichment, or Grouse rich layer. Add a non-Goose ACP fake server to the spine tests.
2. **Portable core.** Parse initialization capabilities and extract the standard ACP surface
   without changing existing Goose behavior.
3. **Turn/replay hardening.** Accept late chunks, use dual end signals where available, and
   provide a full-load fallback when replay metadata is absent.
4. **Goose enrichment probes.** Move `_goose/unstable`, `_meta.goose`, resync, and Goose-only
   rendering behind the capability matrix.
5. **Grouse rich layer.** Gate grouse-tools and assistant features behind the verified handshake
   and existing settings gates. Preserve stdio fallback and mixed-fleet compatibility.
6. **Portability and synchronization proof.** Run the base client against a non-Goose ACP server
   and run two-client synchronization tests. Split the parity ledger into portable, Goose, and
   Grouse surfaces.
7. **Deployment hardening.** Pin images, add HTTP authentication/readiness, make state discovery
   lazy or periodic, and document the session-extension freeze. Do not introduce bootstrap
   daemons or a grouse-tools cron process.

## Non-goals

- A new vector database or a client-to-client synchronization protocol.
- Moving assistant-state's database or turning grouse-tools into a generic Nextcloud proxy.
- A grouse-tools scheduler/cron daemon or client-spawned persistent bootstrap process.
- Unauthenticated internet-exposed HTTP or floating-`main` installation.
- Removing legacy extension blocks before the mixed fleet has upgraded.
- Changing project RAG, project memory, or compaction semantics as part of this ADR.

## Acceptance criteria

1. A non-Goose ACP server supports basic chat, prompt streaming, permissions, and cancellation;
   Grouse-only surfaces are hidden rather than broken.
2. Two clients on one server observe project edits, session filing, My Day actions, thread maps,
   and sensitivity changes after refresh without duplicate threads or ghost rows.
3. Offline caches are visibly stale; reconnect revalidates freshness and never repaints an
   in-flight turn from an incomplete replay.
4. Enabling Grouse through capability detection preserves sessions and user data without a
   re-login. The documented new-chat requirement for extension changes is respected.
5. Versioned grouse-tools operations fail closed on an incompatible server; legacy fallback is
   limited to an explicit unknown-tool response.
6. Rust spine tests, grouse-tools tests, parity checks, and a two-client integration test cover
   the portable and synchronized paths.

## Related work

- **#191:** the client-spawned bootstrap scheduler design is rejected by this architecture and
  should not be resumed in its current form.
- **#190:** runtime health/readiness remains useful deployment hardening, not a reason to add a
  scheduler daemon.
- **#179 / #59:** project documents and RAG remain separate server-owned features.
- **#3:** project memory remains a separate server-owned design question.
- **#185 / #186:** compaction timestamp and compaction effort remain independent issues.
