# Roadmap to Grouse 1.0

- **Status:** Proposed
- **Date:** 2026-12-28
- **Architecture reference:** [Portable ACP client ADR](ACP-AGNOSTIC-CLIENT.md)
- **L0 status (2026-12-29):** Implemented, reviewed, and validated; later layers remain planned

## Design and implementation status

The guiding principles, layer boundaries, and architecture reference are recorded design decisions. L0 is implemented and validated; this does not imply completion of Layers 1–6. The final L0 review found no remaining correctness blockers. Validation evidence below applies to the final L0 diff; CI results are tracked separately on its pull request.

## Guiding principles

1. **Portable ACP first.** The base client works with Goose and non-Goose ACP servers. Grouse-only
   behavior is optional and capability-detected.
2. **Server-owned synchronization.** Sessions, projects, assistant state, thread maps, and shared
   configuration are authoritative on the server. Client caches are paint-only.
3. **Rich features are gated, not required for base chat.** A missing Grouse capability must not
   break the portable client or cause data loss during upgrade.
4. **No bootstrap scheduler daemon.** Background work remains Goose-native or an explicitly gated,
   persistent server feature with idempotency and restart recovery.
5. **Accessibility has a 1.0 baseline and a 2.0 modality roadmap.** Basic accessible interaction is
   a release requirement; speech-to-speech, Home Assistant provider plug-in, and Android Auto
   interactive conversations are evaluated for 2.0.
6. **One UI lock-down before release.** After rich features land, freeze feature work for a single
   consolidated UI organization pass with an optional tutorial—no new features.

## Layer 0 — Portable foundation (prerequisite)

Complete the architecture in [the ACP ADR](ACP-AGNOSTIC-CLIENT.md):

- Parse and retain ACP initialization capabilities.
- Separate standard ACP behavior from Goose `_goose/unstable/*` and `_meta` enrichment.
- Harden turn-end, late-chunk, replay, and full-load fallback behavior.
- Add a non-Goose ACP fake server and two-client synchronization tests.
- Keep client caches explicitly paint-only and marked with freshness/`cached` state.

**L0 exit evidence — completed against the final diff on 2026-12-29:**

- [x] Final L0 diff review completed; no remaining correctness blockers.
- [x] Standard ACP remains the base path, with Goose enrichment and grouse-tools gated by verified capabilities. Plain-ACP tests cover lookalike Goose metadata, unavailable capabilities, and degradation.
- [x] Passing scripted-server coverage includes initialization capabilities, standard-only RPC/metadata behavior, turn-end and late chunks, replay/full-load fallback and rollback, cache freshness/`cached` state, and two-client synchronization.
- [x] A real non-Goose ACP server built with the official Rust `agent-client-protocol` SDK passed chat, permission-response, and cancellation smoke tests. The temporary smoke server and its files were removed after recording the result.
- [x] Two-client integration evidence includes both scripted plain-ACP servers and an explicit successful run of the opt-in live-Goose test, with exact user-marker rows checked for duplicates.
- [x] Android and desktop degradation behavior checked: cached rows are identified, unknown message counts are not rendered as `-1`, and desktop capabilities refresh on disconnect/error.

**Validation record**

- Rust: 508 unit tests, 47 spine tests, 19 plain-ACP tests, and 2 two-core tests passed; Clippy passed with `-D warnings`; the parity ratchet passed.
- grouse-tools: 45 tests passed.
- Live Goose: `real_goose_two_clients_observe_a_server_owned_write` passed against a real server on the final core.
- Non-Goose: real SDK-server chat, permission, and cancellation smoke tests passed; the temporary smoke server and files were removed afterward.
- Desktop: all 10 CTest tests passed with `QT_QPA_PLATFORM=offscreen`; QML lint completed with only pre-existing warnings.
- Android: release APK `versionCode 336` built and release-signature-verified, and was shared for installation. The earlier `versionCode 335` build was installed successfully by the user.

## Layer 1 — Fully functional Goose/oi-kit ACP client

**L1 baseline status (2026-12-30):** the parallel core, Android, and desktop/Roam audits are
complete. Permission cancellation and session attribution, portable elicitation, authoritative
empty-config handling, outcome-aware deletion, unknown-SAF-size rejection, and target-session
capability gating have fixes with regression coverage. Optional ACP boolean config options and
plain-ACP reconnect coverage are implemented with regression tests. A live Roam supervisor test
also passed a real stream drop, second dial/handshake, and same-displayed-session resume against a
disposable local host. The L1 source baseline is complete; release/device validation and macOS
Swift binding regeneration remain separate platform work.

**L1 validation (2026-12-30):**

- Rust: the full serial default workspace suite passed (515 `grouse-core` unit tests plus all
  integration targets; live tests are ignored by default), including the plain-ACP reconnect tests;
  Clippy passed with `-D warnings`.
- Live Roam: both the transport initialize smoke and `live_supervisor_redials_and_resumes_displayed_session`
  passed with a fresh temporary identity and a disposable host. The production `goose-roam` service
  was not restarted.
- Desktop: all 9 CTest suites passed with `QT_QPA_PLATFORM=offscreen`; QML lint completed with only
  the existing unqualified-access warnings.
- Android: JVM tests passed, and the committed Kotlin bindings and ARM64/x86_64 native libraries
  regenerated byte-identically.
- Parity: the self-test and ledger check passed. macOS Swift was not built on this Linux host.

The 2026-12-30 synchronization follow-up also closed the fresh-cache/reopen race: post-load
verification retries with a bounded merge when a write lands during suppression, busy opens are
coalesced until the active replay ends, and deferred opens force a cache repaint so an Android shelf
cannot hide newer rows. APK 340 was validated on cygnus without a full reload. File downloads also wait briefly for a Goose-capable endpoint during `Syncing` instead of reporting a false capability error; APK 341 was validated on cygnus.

The existing client provides most of this layer. Finish the remaining baseline work rather than
starting a rewrite:

- sessions, prompt streaming, tools, permissions, config options, cancellation, and reconnect;
- native Android and desktop shells over the shared Rust core;
- standard ACP elicitation and permission flows;
- transport-independent behavior across WebSocket and Roam framing;
- documented behavior when optional ACP capabilities are unavailable.

**Exit criteria:** the portable client passes the spine tests and a non-Goose ACP smoke test, with
no Grouse-only dependency in the base path.

## Layer 2 — Rich client features using `_meta` tags

Use tags for **creation-time organization and server-side filtering**, not as a mutable database.

Included candidates:

- `grouse.mode` for dev mode and dev-only UI;
- `grouse.project` for basic project grouping and filing chats at creation;
- additional organization tags that have a clear server-side filter/read use case;
- graceful degradation when a server does not return or honor tags.

Explicit limitations:

- Tags written at `session/new` are not an arbitrary mutable metadata store.
- They cannot carry project instructions, memory, RAG documents, or authoritative cross-client
  project state.
- A client-local association index is only a cache/compatibility hint, never the source of truth.
- Features requiring `_goose/unstable/*`, hidden auto-mode tool calls, or mutable server state move
  to Layer 3 rather than being disguised as tag-only features.

**Exit criteria:** dev mode and basic project organization work across clients using server-side
tags/filtering, with no client-local authoritative project index and no data loss when tags are
unsupported.

## Layer 3 — Rich Grouse features

These are 1.0 candidates, but each must pass its own safety and compatibility gate before being
enabled. An unfinished feature must remain feature-flagged off rather than shipped broken.

### 3.1 Project instructions

- Server-owned project source/instruction document.
- Keyed, idempotent prompt append containing project identity, display name, project ID, and
  instructions.
- Best-effort display-name lookup with project-ID fallback.
- Legacy Goose project behavior remains available during migration; no implicit migration of
  existing `projectId` associations.

### 3.2 Project memory

- Versioned, project-ID-scoped server storage with compare-and-swap updates and fail-closed
  authorization.
- Tool-based retrieval/update first. Do not auto-load an unbounded memory store into every prompt.
- Any automatic memory block must be bounded, versioned, and explicitly opt-in or capped.
- Global Goose memory remains a separate layer.

### 3.3 Project RAG

Follow the design in #179 and the broader workspace discussion in #59:

- Explicit **Add to project** action; ordinary composer attachments are not implicitly indexed.
- Server-owned documents, extraction, chunking, lexical + semantic retrieval, citations, and
  deletion/freshness handling.
- Project and owning-server isolation, including Roam peers.
- Agentic retrieval first; automatic prompt injection only after measured quality, latency, and
  context-budget review.

### 3.4 Idle auto-compaction

Follow #189:

- Opt-in server-side policy with idle/context thresholds, cooldown, and per-session opt-out.
- Active turns, permission requests, hidden/assistant/scheduled sessions, and unsaved work are
  excluded.
- Define interaction with Goose's existing automatic compaction and prevent duplicate loops.
- Roam peers use their own server's policy and state.
- Do not implement this as a grouse-tools cron daemon or client-spawned bootstrap process.

### 3.5 Unified push notifications

- Learn and persist the per-device UnifiedPush endpoint safely.
- Support full and minimal Android builds, including local-push-only limitations and honest
  failure reporting.
- Protect notification contents and task-review announcements with the existing guard model.
- Verify delivery and reconnection behavior on both clients.

### 3.6 Assistant mode / My Day / threads

- Requires a healthy assistant-state backend and the grouse-tools state proxy.
- Preserve server-owned thread maps so two clients open the same thread conversation.
- Keep prepared-send hash, recipient, action, and ambiguous-outcome safety checks intact.
- Enable assistant features only after state discovery, notification, and failure-path tests pass.

**Layer 3 exit criteria:** every enabled feature has server ownership, authorization, migration,
failure, and two-client tests. Disabled or unavailable features degrade to the portable client.

## Layer 4 — Consolidated UI lock-down and optional tutorial

After Layer 3 is feature-complete, freeze feature work for one consolidated UI overhaul before
release:

- Organize navigation, settings, project/dev/assistant surfaces, terminology, and information
  architecture without adding new features or protocol behavior.
- Preserve existing settings and avoid a reset or forced migration.
- Optionally add a tutorial mode, off by default, dismissible and replayable, with no data collection.
- Treat this as a UI-only change plus the optional tutorial. Do not use the phase to smuggle in new
  features, scheduler work, or protocol changes.
- Run Android and desktop visual/regression checks, including accessibility and small-screen layouts.

**Exit criteria:** the feature freeze is respected, the UI is coherent on both clients, and the only
new user-facing behavior is the optional tutorial.

## Layer 5 — 1.0 release hardening

Before tagging 1.0:

- Security review: credentials stay out of agents, guards enforce caller keys, HTTP is authenticated
  or restricted to a trusted network, images are pinned, and readiness checks are meaningful.
- Complete Rust, grouse-tools, Android, desktop, parity, and two-client integration tests.
- Test upgrade, downgrade/rollback, offline/reconnect, stale-cache, and mixed-version behavior.
- Publish installation, upgrade, compatibility, and known-limitation documentation.
- Produce consistent Android, desktop, grouse-tools wheel/container artifacts with synchronized
  versions and required signatures.
- Triage open issues. #185 and #186 are not silently added as 1.0 blockers; make their disposition
  explicit in the release plan.

**1.0 definition of done:** all enabled features meet the gates above, the portable baseline and
rich Grouse paths pass their tests, and installation/upgrade/rollback are documented and verified.

## Layer 6 — 2.0 accessibility and advanced modalities

Keep the following out of the 1.0 critical path unless a small accessibility fix is independently
ready:

- speech-to-speech interactive conversation;
- Home Assistant provider plug-in;
- Android Auto interactive conversations.

Evaluate latency, safety, distraction, privacy, model cost, and platform constraints before
scheduling them. The 1.0 baseline should still include accessible labels, keyboard navigation,
contrast, reduced motion, and transcript/caption access where the platform supports them.

## Related issues

- [Portable ACP architecture ADR and #192](ACP-AGNOSTIC-CLIENT.md)
- #189 — server-side idle auto-compaction
- #190 — runtime health and readiness
- #179 / #59 — project documents and RAG
- #3 — project memory
- #185 / #186 — compaction timestamp and effort
- #191 — rejected client-spawned bootstrap scheduler design; do not resume in its current form
