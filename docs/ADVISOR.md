# The dev-chat advisor

Status: **shipped as an end-of-turn review; OMP-parity is phased.** This file owns the
rationale for the advisor and the plan for closing the gap to Oh My Pi's advisor. The
implementation lives in `core/grouse-core/src/advisor.rs` (prompt + note shaping, no network),
`core/grouse-core/src/hidden.rs` (the hidden side channel, the pin, the emit), and one card per
client.

## What ours is

A second opinion on the turn that just ended, in a **dev** chat (`grouse.mode=dev`), when the
"Review each dev turn with an advisor" switch is on (global, off by default).

- **Every turn.** Tool-using or not: a turn that only talks can still be wrong about what was
  asked, and gating on tool calls made a working advisor look dead.
- **One turn of context, by construction.** The review runs on a hidden session
  (`session/new` with `_meta.hidden`, never listed), is prompted once, and is truncated back to
  empty afterwards, so nothing accumulates and nothing from the rest of the chat can leak in.
  The prompt carries: the user's ask, the tools the turn ran with clipped arguments and
  results, and what the agent told the user.
- **The prompt frames it as an advisor**, not an author: no authority, nothing it writes is
  executed, silence by default (`nothing material`), cite the file/command/line, no praise,
  no restating, no style, no scope policing, no unsolicited backwards compatibility.
- **Notes are filtered before they are shown.** `advisor::notes` keeps the bullets, drops
  acknowledgements (`lgtm`, `no issues found`), repeats and anything past the sixth, and falls
  back to a prose answer rather than discarding a review that ignored the format.
- **Model is per SERVER**, not per client: `GROUSE_ADVISOR_PROVIDER` / `GROUSE_ADVISOR_MODEL`
  are read from the chat's own goose (`_goose/unstable/config/read`) and pinned on the hidden
  session (`provider` then `model`). Unset, the review runs on the server's default.
- **The agent answers the notes in ONE new turn.** A review carrying a `concern` or a
  `blocker` sends a follow-up prompt into the chat: here are the notes, fix what is right, say
  why where it is not, do not repeat the previous answer. The exchange lands in the transcript,
  so the advice is acted on instead of archived. Guards: one follow-up per reviewed turn, the
  follow-up turn is never reviewed (and its live advisor is silent), and a review with only
  `nit`s costs no turn. A sticky `system_prompt_extras` entry was tried first and rejected: it
  re-sends the advice on every inference, so the agent re-reads it forever and never acts.
- **Delivery is an ITEM**: each note is `ItemKind::Advisor` in the chat's store — an ordinary
  text row whose `detail` is the severity — so it reaches every client through the path a
  thought or a tool call takes, in the order it arrived, and a background chat keeps its notes
  in the store until it is opened. In the stream, in the order the notes arrived — mid-turn notes
  land mid-turn — badged as the advisor's (severity gutter, icon, "Advisor", severity) and
  otherwise an ordinary message. There is no card, no panel and no anchor. Notes raised for a
  chat that is not on screen join that chat's stream when it is opened. (The desktop still draws
  a card at the end of the stream; bringing it to rows is the open parity item.) every note still held for that
  chat (a turn's live note and its post-turn review are the same card), newest first,
  de-duplicated, capped, with tap-to-jump to the turn the newest note is about. There is no
  reviews dialog and no per-review history UI — the card is the surface, and dismissing it
  clears the chat's notes.

## What Oh My Pi's advisor is

Source: `can1357/oh-my-pi`, `packages/coding-agent/src/advisor/` and
`src/prompts/advisor/system.md`; description in "Building Your Own Advisors in Oh My Pi"
(james-carr.org, 2026-10-02).

- **Continuous, not end-of-turn.** "After each update from the primary agent, it receives only
  the new transcript delta: the agent's reasoning, its tool calls, and the results." It "watches
  every update and speaks up on its own" — the stated point is "a nudge while changing course
  is still easy… with no separate review turn". `reviewMode: agent-end` exists to review only
  when the agent yields, which is **exactly our shape** and is what the author uses for his
  narrower reviewers.
- **Notes carry a severity** and are delivered accordingly: `nit` → next turn boundary;
  `concern` → when the primary yields, **as a card if it already gave its final answer**;
  `blocker` → may interrupt work in progress or wake a finished turn.
- **One tool, `advise`**, schema `{note, severity?}`; delivered wrapped as
  `<advisory severity=… guidance="weigh, don't blindly obey">`.
- **Emission guard** (`emission-guard.ts`): drops content-free notes, duplicates
  (`message-fingerprint.ts`), caps non-blockers per update (default 4, blockers exempt), plus a
  loop guard and tool-result eviction.
- **Read-only tools** (`read`, `grep`, `glob` by default) so a claim can be verified before it
  is raised; a rotatable grant per advisor.
- **Review priorities** in `WATCHDOG.md` (user + every directory from cwd to the git root),
  appended to the advisor's system prompt and never seen by the primary agent. Multiple
  advisors in `WATCHDOG.yml` (name, model, tools, instructions, `reviewMode`, `reviewInterval`,
  `maxNotesPerUpdate`, `syncBacklog`).
- **Status surface**: `/advisor on|off|status|dump|configure`.

## The gap

| property | OMP | ours |
|---|---|---|
| when it reviews | every update (default), or yield-only (`agent-end`) | turn end only |
| can interrupt / wake a finished turn | yes (`blocker`) | no — the turn is over, the note is for the human |
| severity on a note | `nit` / `concern` / `blocker` | none; one prose review |
| tool access to verify a claim | `read`/`grep`/`glob`, extendable | none — sees only the clipped call record |
| per-project review priorities | `WATCHDOG.md`, walked to the git root | none (prompt is fixed) |
| multiple advisors | `WATCHDOG.yml` roster | one |
| status/dump | `/advisor status|dump` | turn log lines only |
| context | transcript delta (grows over a chat) | exactly one turn, by construction |

Deliberate non-goals for us: multiple advisors, `syncBacklog`, and the `advise` **tool**
(we are a client, not the agent — the review is a model call on a hidden session, and a tool
schema buys nothing we cannot get from a prompt plus a parser).

## Phases

**Phase 1 — notes with severity** (DONE, ABI 22).
`advisor::notes` parses `- [blocker|concern|nit] text` (and `severity: text`, and a bare line),
never demoting an untagged or unrecognised note below `concern`; the guard still runs. The
listener is `on_advisor_report(session_id, notes: Vec<AdvisorNote{severity, text}>)` — the
event name and arity are unchanged, the payload is now an array, which is why the C ABI version
went to 22 rather than the table layout changing. Both clients render a badge per note
(`blocker` = error colour, `nit` = muted) in the card and in the reviews dialog. Delivery stays
post-turn (OMP's `agent-end`); `nit` is not deferred to a boundary, it is simply the quiet end
of the same card.

**Phase 2 — verification without granted actions** (DONE).
Measured against the live server first: a hidden session ALREADY inherits the server's tools
(`session/new` with `mcpServers: []` adds none, it does not restrict), and under
`smart_approve` a read-only `ls` ran with no permission prompt at all. So the advisor is told it
may VERIFY — read, search, list, at most three calls, never anything that writes, deletes,
builds, tests or changes state — and to say a claim is unverified when it could not look.

The safety half is in the core, not the prompt: a permission request raised on a side-channel
session is **refused immediately** (`Core::permission` → `respond_permission(Cancelled)`) and
logged. Without that, a tool needing approval parks forever — the request is only forwarded for
a DISPLAYED chat, and `session/prompt` has no timeout, so one risky call would have wedged the
review for the life of the process. A reviewer that cannot look says less; it does not hang.

**Phase 3 — review priorities, operator and project** (DONE).
Two sources, deliberately different mechanisms:

- **`GROUSE_ADVISOR_RULES`** in the chat's goose config: free text read by the core
  (`_goose/unstable/config/read`, like the model pin) and placed ABOVE the turn in the prompt —
  the lens the turn is read through, not an appendix. Operator-level: it applies to every dev
  chat on that server.
- **`.grouse/ADVISOR.md`** in the session's cwd, or any parent up to the repository root: the
  advisor reads it itself, because that filesystem is the SERVER's, not the client's. The prompt
  names the absolute cwd and asks for the file; nothing on our disk is consulted, so a peer chat
  reads the peer's rules and a main-wire chat reads the container's.

Both are capped (2,500 chars of operator rules) and both are optional: with neither, the prompt
has no extra section at all. Notes are asked to cite the rule they rest on, which is what makes
a project policy checkable rather than a matter of taste.

**Phase 4 — mid-turn review** (first slice DONE: step boundaries).
OMP reviews every update; we review at **step boundaries**, which is the granularity the turn
actually has a shape at (a step closes where the agent finishes a tool run and starts the next
thing). The hook is `step_closed` — the same event the run-labeller uses.

- **Delta, not transcript.** Each review gets the runs closed since the last look plus the
  ask, under an instruction that the turn is STILL RUNNING: raise only what is worth
  interrupting for (wrong direction, destructive step, a claim that does not hold), never
  "this is unfinished".
- **Budget and pacing, per turn:** at most 3 reviews, at least 20 s apart, cleared when the
  turn ends. Measured need, not caution: one turn in this repo closed 1,637 steps.
- **Its own hidden session** (`advisor-live:<endpoint>`, purpose `live:<endpoint>`), so a live
  review can never collide with the post-turn one on the side-channel slot — the post-turn
  review is the authoritative read of the finished turn and must not be dropped because a
  live one happened to be in flight.
- **Turn-scoped memory lives in the core**, keyed by note fingerprint: each review runs on a
  truncated session and cannot see what it said last time, so the core holds the turn's set of
  already-raised notes and drops repeats before they are delivered.
- **Delivery is the same** `on_advisor_report` → the clients' card, held per chat. A live note
  anchors to the row that exists NOW (the turn in flight), not to the previous turn's last row.

Deliberately NOT done, and why: **no interrupting and no waking a finished turn.** OMP's
`blocker` can abort in-flight work because it *is* the agent; we are a client. Two options were
considered and both are worse than holding the note:

- `session/steer` would inject the advice into the running turn — it changes what the agent is
  producing, on a model's say-so, mid-flight, with no human in the loop. A wrong steer is a
  wrong turn.
- Prompting the finished turn again is not a thing goose offers; the turn is over.

So a `blocker` is delivered as a note while the turn runs and as a card when it is done: the
human decides, and the next send can carry the advice. That is a real gap against OMP, stated
rather than papered over.

## Invariants to keep

- A review never enters the transcript (it would be replayed into the conversation and sent
  back to the model as history, and the advisor would end up reviewing itself).
- The review's context is one turn; nothing else reaches the hidden session, and it is emptied
  after each use.
- A declined or failed review is silent to the reader; the reason goes to the turn log.
- The switch is global and off by default; a dev chat's card is always on screen so "no card"
  can never mean "no advisor".
