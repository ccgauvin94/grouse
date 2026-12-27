# macOS — the SwiftUI client

The plan for macOS is the same shape as Android: a thin native UI over the one Rust core,
consuming the **uniffi Swift bindings**. `clients/macos/` holds the spike **and** the
first slice of the app.

Read `AGENTS.md` at the repo root for the architecture and `docs/PARITY.md` for the ledger a
new client joins.

## Why a spike first

Everything protocol-side is already in `core/` (transport, TLS, roam/iroh, the session
pipeline, transcript windowing, cache policy, permissions, recipes, tasks, the advisor).
None of it is written on the Mac side yet — `clients/macos` did not exist — so the first
question is not "how big is the UI", it is **does the binding boundary work on Darwin at
all**: does uniffi's Swift output compile against this interface, do the listener
callbacks arrive, do the async intents round-trip, does a real TLS WebSocket come up.

The spike answers that in an afternoon instead of a month into a UI. It is a CLI on
purpose: no settings, no storage, no AppKit. If it runs, the phases below hold.

## Run it

On the Mac (it cannot be built on the Linux host — no Apple SDK, no `lipo`, no `swift`):

```sh
cd clients/macos
./build.sh --host-only      # this machine's arch; drop the flag for a universal build
open build/Grouse.app       # first launch asks for host / port / secret key / cwd
```

The CLI that ships in the same package is the fast way to tell "the core is broken" from
"the UI is broken":

```sh
GROUSE_HOST=goose.gauvin.id GROUSE_PORT=443 GROUSE_KEY=<secret> \
  ./.build/debug/grouse-spike
```

What the spike's steps prove:

| step | proves |
|---|---|
| `connect` | the TLS WebSocket + `X-Secret-Key` transport works from a Rust core inside a Swift process |
| `listSessions` | an intent → reply round-trip, and that listener events (`onSessions`) cross the FFI boundary |
| `openSession` | the transcript stream: `onItem`/`Upsert`/`AppendText`/`Window` arrive with usable rows, and the cache dir is usable |
| `sendPrompt` | a full turn: prompt in, streamed reply out, `onRunEnded` |
| `onUsage` | the token accounting a context donut would show |

Flags: `--no-send` stops before prompting. Env: `GROUSE_TLS=0` for a plain-ws dev host,
`GROUSE_CWD` (must exist **inside the goose container** — `session/new` requires one),
`GROUSE_CACHE` (defaults to `~/Library/Caches/grouse-spike`).

## What the spike already found

- **The bindings generate cleanly**: 9,231 lines of `grouse_core.swift` plus 930 for roam,
  from `uniffi-bindgen-swift`. The interface is Swift-shaped as-is: `Core(listener:cacheDir:)`,
  `connect(config:)`, `openSession(sessionId:)`, `sendPrompt(prompt:expect:)`, and a
  `CoreListener` protocol for everything the core pushes.
- **Bindings must come from a DEBUG build.** The workspace's release profile sets
  `strip = true`, which removes the uniffi metadata sections bindgen reads — the Android
  script already documents this for Kotlin (`scripts/build-android-libs.sh`), and it bites
  the Swift path identically. Only the `.a` that gets linked is a release build.
- **Both generated listener protocols have one requirement per event and no defaults.**
  Every conformance would have to stub all of them, and each new listener event the core
  gains breaks that conformance. `Sources/GrouseCore/ListenerDefaults.swift` and
  `UnstableListenerDefaults.swift` supply no-op defaults via protocol extensions, so each
  conformance implements only what it uses.

## Tests

```sh
./build.sh --host-only   # once: writes Package.swift and the core library
./test.sh                # Tests/GrouseTests (Swift Testing)
```

They cover the app's own logic: the Assistant board rules and the `onTasks` parser
(`Assistant.swift`, the same rules as the phone and the desktop), closing, and how
attachments are split (images inline, other files uploaded, large images shrunk).

## What CI checks (and what it cannot)

The Swift builds **only on a Mac**: this account has no macOS runners — a `runs-on:
macos-14` job is cancelled before it starts ("The configuration 'macos-14-arm64-us-default'
is not supported"; macOS minutes are not free for a private repo). So the first version of
`.github/workflows/macos.yml` was replaced with a job that runs on Ubuntu and guards the
two invariants that need no Darwin:

1. **The bindings still generate.** `check-bindings.py` runs `uniffi-bindgen-swift` against
   a debug host build, so a core change that breaks Swift generation is caught here and not
   on the Mac.
2. **Both listener defaults keep up.** It compares the generated `CoreListener` and
   `GrouseUnstableListener` protocols' requirements — full signatures, not just names —
   against `ListenerDefaults.swift` and `UnstableListenerDefaults.swift`, and fails with the
   exact signature to paste. That is what stops a new or re-shaped core event (for example
   `owner`/`requestId` on a form callback) from silently breaking a conformance that only
   compiles on someone's laptop.

Run it yourself: `python3 clients/macos/check-bindings.py <path-to-libgrouse_core.so>`
(a debug build — see the strip note above).

## What the first slice of the app does

`Sources/Grouse/` is phase 1, part one — the parts that touch the core, before the polish
that makes it pleasant:

- **connect** over TLS with `X-Secret-Key`; settings in `UserDefaults`, cache in
  `~/Library/Application Support/grouse`
- **sidebar** in two tabs — Chats (a collapsible Projects section of cards, then a
  collapsible Chats section) and Roam (one card per peer) — with the `</>` dev marker, and **new chat / new dev chat** (⌘N,
  ⌘⇧N) — a mode is written at creation because it cannot be changed afterwards
- **transcript** built from the core's item ops, keyed by the core's row ids, plain while
  streaming and rendered once the turn ends
- **composer**: Return sends, ⌥↩ starts a new line. Under the text: attach (📎, or drop
  files on the box; uploaded through the core's `sendPromptWithPaths`), the model picker,
  the context ring, and one round button that is Send, or Stop while a reply runs and
  nothing is typed (⌘. also stops)
- **slash commands** (gh#125): typing `/` suggests what the server announced — name,
  input hint and description, recipe commands included — plus the local `/advisor` while
  the advisor switch is on
- **files / artifacts** (gh#123): the toolbar's folder button lists the chat's files and
  images (the core's `artifacts(sessionId:)` shelf), with Fetch/Open for shared files
- **context**: click the donut for the breakdown by category (expand one for its parts),
  with Compact and Clear Context; right-click the donut for the same actions
- **reload**: the toolbar's ↻ (or Chat ▸ Reload Chat, ⌘R) fetches only what changed;
  its menu (or ⇧⌘R) replays the whole chat from the server
- **chat text size**: View ▸ Bigger/Smaller/Actual Size (⌘= ⌘- ⌘0) or Settings ▸ Chat;
  scales messages, thinking, Markdown headings and code, not the chrome
- **tool approval** driven by the server's own options (the four answers the KDE dialog
  lost for months). Requests are queued by tool-call id and the sheet names the owning
  chat and wire, so a second approval cannot strand the first; recipe-parameter and
  elicitation forms are queued by the core's request id and answered with that id
- **thinking** and **tool** rows that expand
- **advisor** card above the composer, driven by the global Dev switch
- a status line with the wire state, the context count and replay progress

The sidebar also lists roam peers from the core's roam callbacks and their chats from
`allSessions()`; opening one asks `sessionOwner` which wire owns it. Server-shared files get
a Download/Open action driven by `FileEvent`, and Stop is driven by `onActiveRun`. A peer's
pinned card fingerprint is read from the core and can be cleared from the peer's context
menu; the next dial re-enrolls the pasted card (verify it out of band first).

Deliberately NOT yet: Markdown as real block views, inline image rendering, full roam configuration,
recipe/schedule authoring (the server-initiated parameter form IS implemented),
skills/extensions, threads, MCP Apps, notifications, speech, and the two scroll/windowing
refinements. Each is a known, sized piece rather than a surprise.

## Layout

One SwiftPM package, two executables:

```
clients/macos/
  build.sh                 Rust (host or universal) → bindgen → SwiftPM → Grouse.app
  check-bindings.py        the CI guard (bindings generate; every listener has a default)
  Package.swift.in         templated by build.sh with the local lib path
  Sources/Grouse/          the app: SwiftUI shell, CoreBridge, ChatModel, views
  Sources/grouse-spike/    the CLI smoke test, and the check that the core links
  Sources/GrouseCore/      generated bindings (gitignored) + ListenerDefaults.swift
  Sources/GrouseCoreFFI/   generated C headers + our module map (gitignored)
```

One package on purpose: the bindings are generated once and `ListenerDefaults.swift` exists
once. Two would have meant two copies of both, and the drift that follows.

## If the spike passes: the app, in phases

Estimates for one person; the repo's own rules make the middle phases bigger than they look.

| phase | work | rough |
|---|---|---|
| 0 | the spike (above) | 2–3 d |
| 1 | app shell, sidebar (sessions/projects/roam), mode choice at creation, chat surface, composer, attachments/images, provider+model picker — **part one is in the tree** | 1.5–2 wk |
| 2 | the three behaviours that are RULES, not code: incremental transcript updates (never republish the list), newest-60 windowing with `load_older` anchoring, and scroll pinning (pin from layout, decide on *settle*, stop when content height stops changing). SwiftUI gives none of it for free | 1 wk |
| 3 | Settings + Dev, context panel, permission/elicitation dialogs, advisor card, recipes, schedules, skills, extensions, My Day, threads | 2–3 wk |
| 4 | MCP Apps: `WKWebView` plus a loopback host (the port of `appbridge.cpp`), or the browser-handoff path only | 3–5 d |
| 5 | OS integration: notifications + "is the app frontmost" (the core already owns the policy), speech over `speak.rs` chunks, dictation, a global entry point (no KRunner here — an App Intent, or an `excluded:` row) | 3–5 d |
| 6 | Release: codesign, notarize, DMG, a `macos.yml` workflow | 1–2 d |
| 7 | The ratchet (below) | 1 d |

**~6–9 weeks for real parity; ~2 weeks to something you would use daily** (0–2 plus
settings and notifications).

## Joining the parity ratchet — deliberately last

`scripts/check-parity.py` discovers an active client from sources, but only for names in its
`CLIENT_SUFFIXES` map. `macos` is not in it, so this directory does **not** yet demand a
column — that is intentional while it is a spike. The moment it should count:

1. add `"macos": (".swift",)` to `CLIENT_SUFFIXES`,
2. add a `macos` column to `docs/PARITY.md` with a disposition for all 90-odd rows
   (`yes: path#token` anchors that the checker greps, or `excluded:` with a reason),
3. raise the pinned `excluded = N` by exactly the number of exclusions added.

Do 1 without 2 and CI fails with 90 violations at once — which is the ratchet working, and
also the reason not to register the client until the app has surfaces to point at.
