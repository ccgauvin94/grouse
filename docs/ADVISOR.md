# The dev-chat advisor

Status: **shipped as an end-of-turn review; OMP-parity is phased.** This file owns the
rationale for the advisor and the plan for closing the gap to Oh My Pi's advisor. The
implementation lives in `core/grouse-core/src/advisor.rs` (prompt + note shaping, no network),
`core/grouse-core/src/hidden.rs` (the hidden side channel, the pin, the emit), and one inline row
per note in each client.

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
  - **All of it comes from a snapshot taken the instant the turn sealed** (`TurnSnapshot`: ask,
    reply, run ids, and anything the user typed while the turn ran). Never from live state at
    review time: `finish_turn` drains the prompt queue before the review task runs, so a queued
    send would hand the review the NEXT turn's rows and ask. Two more bugs came from reading it
    live (2026-12-02): the store's agent role is `agent`, so a filter for `assistant` matched
    nothing and every review reported "the turn produced no reply text"; and a steer is a
    `user` row, so "walk back to the last user row" stopped before the reply it was after. A
    steer now travels in the prompt as its own section — it is part of what the turn had to
    satisfy, and the ask alone cannot carry it.
- **The prompt frames it as an advisor**, not an author: no authority, nothing it writes is
  executed, silence by default (`nothing material`), cite the file/command/line, no praise,
  no restating, no style, no scope policing, no unsolicited backwards compatibility.
- **Notes are filtered before they are shown.** `advisor::notes` keeps the bullets, drops
  acknowledgements (`lgtm`, `no issues found`), repeats and anything past the sixth, and falls
  back to a prose answer rather than discarding a review that ignored the format.
- **Model is per SERVER**, not per client: `GROUSE_ADVISOR_PROVIDER` / `GROUSE_ADVISOR_MODEL`
  are read from the chat's own goose (`_goose/unstable/config/read`) and pinned on the hidden
  session (`provider` then `model`). Unset, the review runs on the server's default.
  - **Both clients can now set it** (gh #49), and the editor writes the server's own config —
    it is not an app preference. Settings → Dev pins Main; each Roam endpoint's page pins THAT
    endpoint (`_goose/unstable/config/{read,upsert,remove}` addressed by peer label, `""` = Main).
    Unset is a DELETED key, never an empty string. The pin is applied when the next review's
    hidden session is minted, so a change needs no reconnect.
  - A model pinned without its provider resolves against whatever the hidden session already
    has; the picker sets both. A model the provider does not serve makes the pin fail loudly in
    the core's log rather than silently disabling the advisor.
- **The agent answers the notes immediately, in one follow-up turn** — no waiting for the
  user to type. When a review carries a `concern` or a `blocker` and the chat is idle, the core
  sends one `session/prompt` carrying the notes and the instruction to fix what is right, say in
  one line why where it is not, and not repeat the previous answer.
  - **The turn exists on the wire as a USER message, and is invisible in the chat.** ACP has
    exactly one way to make the agent run (`session/prompt`, always user role) and no way to post
    a system message into a live session, so immediacy and impersonation are the same coin. The
    prompt therefore starts with `[[advisor]]`, carries the notes (the server never saw our rows)
    and is **dropped by the store wherever it arrives** — no local echo, and the marker filters
    it out of every replay — so what the reader sees is the advisor's rows and then the agent's
    answer. The cost, stated instead of hidden: the server's history holds one user message per
    follow-up that nobody typed, and a client that does not know the marker (the goose CLI) shows
    it.
  - **Nothing to answer costs nothing.** `nit`-only reviews do not spend a turn. A chat that is
    busy holds its notes and `finish_turn` retries, so a review that lands mid-turn is answered
    when the turn releases. The follow-up turn is never reviewed itself (a marker in core state),
    or two models would take turns forever.
  - **A reader who speaks first supersedes the advisor** (2026-12-11). Every prompt *the reader*
    sends bumps that chat's advisor epoch; a review carries the epoch of the turn it reviews and
    is dropped, unshown, if it has moved by the time the notes are ready. That same send drops
    any notes already held, cancels a review call still running (on its hidden session) and
    cancels a follow-up turn already on the wire. Measured in one dev chat over two days: **84 of
    84** follow-ups arrived as a second user message immediately before the reader's own, so the
    agent spent those turns explaining that the note was about a turn it never took. The advisor
    is a second opinion on the turn that just ended — not a queue of obligations that outlives
    the reader's attention.
  - **Rejected alternatives, measured.** A one-turn system-prompt extra
    (`session/system-prompt/set`, keyed, replaced at the next send) is the only non-impersonating
    channel, but it delivers the advice with the user's *next* ask — not at the end of the turn,
    which is what this is for. A permanently sticky extra is worse still: re-sent on every
    inference of every later turn, so the agent re-reads old advice forever.

- **Delivery is an ITEM**: each note is `ItemKind::Advisor` in the chat's store — an ordinary
  text row whose `detail` is the severity — so it reaches every client through the path a
  thought or a tool call takes, in the order it arrived, and a background chat keeps its notes
  in the store until it is opened. Drawn as an ordinary message badged as the advisor's — a
  severity gutter, the icon, "Advisor" and the severity word, then the note — in the order the
  notes arrived. There is no card, no panel, no anchor and no reviews dialog; notes raised for a
  chat that is not on screen join that chat's stream when it is opened.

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
| when it reviews | every update (default), or yield-only (`agent-end`) | turn end only (phase 4 was removed; see below) |
| can interrupt / wake a finished turn | yes (`blocker`) | no — the turn is over, the note is for the human |
| severity on a note | `nit` / `concern` / `blocker` | same three (phase 1) |
| tool access to verify a claim | `read`/`grep`/`glob`, extendable | same intent: ≤3 read-only calls, and the core refuses any permission request raised on a side channel (phase 2) |
| per-project review priorities | `WATCHDOG.md`, walked to the git root | `GROUSE_ADVISOR_RULES` (server config) + `.grouse/ADVISOR.md` in the cwd (phase 3) |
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
(`blocker` = error colour, `nit` = muted) on the row. Delivery is post-turn (OMP's
`agent-end`); `nit` is simply the quiet end of the same review.

**Phase 2 — verification without granted actions** (DONE).
Measured against the live server first: a hidden session ALREADY inherits the server's tools
(`session/new` with `mcpServers: []` adds none, it does not restrict), and under
`smart_approve` a read-only `ls` ran with no permission prompt at all. So the advisor is told it
may VERIFY — read, search, list, at most three calls, never anything that writes, deletes,
builds, tests or changes state — and to say a claim is unverified when it could not look.

**The tool set is now MINIMAL, not inherited** (2026-12-05). Inheriting everything meant the
first review of a session cost **99,674 input tokens and 55.7 s** — every extension's schemas
rode on a request that needs to look at one turn. The advisor's hidden session is minted with
`enabledExtensions: [{type: platform, name: developer}]`, i.e. exactly the read/grep/list surface
the prompt asks it to use (and enough to open `.grouse/ADVISOR.md`): **3,402 tokens, under 3 s**.
A server that refuses that shape falls back once to the default set rather than losing the
review. The run-label summarizer goes further and takes `enabledExtensions: []` (~2,300 tokens).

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

**Phase 4 — mid-turn review** (built, then REMOVED 2026-12-02: not worth the tokens).
A first slice reviewed at step boundaries — its own hidden session, ≤3 reviews per turn at least
20 s apart, turn-scoped repeat suppression. It worked, and it was cut anyway: a review per step
in a real turn (one turn in this repo closed 1,637 steps) is a second model call competing with
the work it is watching, on top of the end-of-turn review that already reads the finished turn
and can raise anything that mattered. Everything it could contribute is in the post-turn review;
what it cost was inference on every long turn. Removed: `schedule_live_advisor`/`live_review`
(hidden.rs), `advisor::live_prompt`, the `live_advisor` per-turn budget/state, and the
`step_closed` hook. The `ItemKind::Advisor` rows, severity, verification and priorities stay.

Deliberately NOT done, and why: **no interrupting and no waking a finished turn.** OMP's
`blocker` can abort in-flight work because it *is* the agent; we are a client. Two options were
considered and both are worse than holding the note:

- `session/steer` would inject the advice into the running turn — it changes what the agent is
  producing, on a model's say-so, mid-flight, with no human in the loop. A wrong steer is a
  wrong turn.
- Prompting the finished turn again is not a thing goose offers; the turn is over.

So a `blocker` arrives as a row and as one immediate follow-up turn: the agent addresses it at
once, but on a model's say-so rather than by interrupting work in progress — the human reads the
same rows and nothing is steered mid-flight. That is a real gap against OMP, stated rather than
papered over.

## Invariants to keep

- A review never enters the transcript (it would be replayed into the conversation and sent
  back to the model as history, and the advisor would end up reviewing itself). The follow-up
  prompt is the ONE user row the core writes without a person, it is marked (`[[advisor]]`) and
  it is never drawn.
- The review's context is one turn; nothing else reaches the hidden session, and it is emptied
  after each use.
- A declined or failed review is silent to the reader; the reason goes to the turn log.
- The switch is global and off by default. A chat that gets no rows is a chat with no review:
  the switch is off, the chat is not `grouse.mode=dev`, or the review found nothing material —
  and the turn log says which (`advisor <key>: …`).
