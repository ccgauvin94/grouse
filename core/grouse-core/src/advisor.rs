// SPDX-License-Identifier: AGPL-3.0-or-later

//! The dev-session advisor: a second opinion on the turn that just ended.
//!
//! Nothing here calls a model — this module is the PROMPT and the parsing, so the
//! register and the caps can be tested without a server. The plumbing (a hidden
//! session per endpoint, the request, the truncate that keeps it empty) is the same
//! path the tool-run summarizer uses, in `lib.rs` (`spawn_advisor_review`).
//!
//! Why a second turn on a hidden session rather than a delegate or a recipe:
//!
//! * a delegate is a SUB-AGENT (it gets its own tools and a turn budget) and its
//!   traffic lands in the transcript — this is a review, not more work;
//! * a recipe is a server-side object with its own instructions and extensions,
//!   which we would be re-pointing at the user's chat every turn;
//! * a hidden session is `_meta.hidden` (`SessionType::Hidden`, filtered out of
//!   every session list), costs one ordinary model call, and is truncated back to
//!   empty afterwards — so it cannot accumulate a conversation of its own.
//!
//! The review is deliberately told to answer "nothing material" rather than pad
//! itself: a reviewer that always finds three things to say trains the reader to
//! ignore it.

use crate::ToolCall;

/// How much of a call's arguments to show. A `write`'s arguments hold a whole file,
/// and the point is the SHAPE of what changed, not a full re-read.
const ARGS_CHARS: usize = 700;

/// How much of a result to show. An `edit` answers with a diff, which is the most
/// valuable thing in the request — but a test run can answer with thousands of
/// lines, so it is capped rather than trusted.
const OUTPUT_CHARS: usize = 500;

/// How much of the agent's own reply to show. Long enough for a summary with claims in it,
/// short enough that the request stays about the turn rather than a transcript.
const REPLY_CHARS: usize = 2_000;

/// How much of a project/operator review-priorities document to carry. Enough for a page of
/// rules; past that the request is mostly policy and the turn stops being the subject.
const RULES_CHARS: usize = 2_500;

/// How many notes one review may carry. Six is what a reader acts on; the model is told the
/// same number, and this is the enforcement (a seventh bullet is dropped, not shown).
pub(crate) const MAX_NOTES: usize = 6;

/// How many calls one review covers. A turn can loop for dozens of steps; a review
/// of the first N is worth more than a request the model truncates itself.
const MAX_CALLS: usize = 24;

/// How hard a note presses. Deliberately three levels, and deliberately NOT a delivery policy:
/// we review after the turn, so everything lands in the same card — the severity is what
/// tells the reader which line to act on first. Oh My Pi uses the same three names for notes
/// it can deliver mid-turn (`nit` / `concern` / `blocker`); keeping them means a future
/// mid-turn mode does not have to re-teach the model a vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Severity {
    Nit,
    Concern,
    Blocker,
}

impl Severity {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Severity::Nit => "nit",
            Severity::Concern => "concern",
            Severity::Blocker => "blocker",
        }
    }

    /// The wire form clients sort and colour by, parsed back from the model's tag. Unknown
    /// words are a `concern`: the default must never quietly demote a real finding to a nit.
    fn parse(word: &str) -> Option<Severity> {
        match word.to_ascii_lowercase().as_str() {
            "nit" => Some(Severity::Nit),
            "concern" => Some(Severity::Concern),
            "blocker" => Some(Severity::Blocker),
            _ => None,
        }
    }
}

/// One piece of advice: what to say, and how hard it presses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    pub(crate) severity: Severity,
    pub(crate) text: String,
}

/// Who the reviewer is, and the register it answers in.
///
/// Framed as an ADVISOR on purpose: a "reviewer" reads as an authority signing off, and a
/// second opinion that believes it is the authority starts policing scope and style. The
/// silence rule and the "nothing material" sentinel are load-bearing — without them the
/// model invents concerns to seem useful, which trains the reader to ignore it.
///
/// Several rules are lifted from Oh My Pi's advisor prompt (can1357/oh-my-pi,
/// `packages/coding-agent/src/prompts/advisor/system.md`), which is the same shape of
/// feature — a second model watching one agent turn — and had already paid for these
/// lessons: never restate what the agent already knows, never police scope or ambition,
/// never demand backwards compatibility nobody asked for, cite evidence or stay silent.
const INSTRUCTIONS: &str = "\
You are the ADVISOR for an agent working in a coding session. You are not the author and \
you have no authority: the agent cannot see this, nothing you write is executed, and the \
user reads it as a second opinion on the turn that just ended.

You see exactly ONE turn: what the user asked, the tools the agent ran and what they \
returned, and what the agent told the user. You do not see the rest of the conversation, \
and you must not assume anything from beyond it.

Say what the turn got wrong or left undone, in at most four short bullets (under 200 \
characters each), most important first. Finish EVERY bullet as a complete sentence with \
terminal punctuation — a cut-off sentence is not a note. Tag EVERY bullet with its severity \
— `[blocker]`, `[concern]` or `[nit]` — and order them by it:
- a defect: a logic error, a wrong condition, an off-by-one, an unhandled failure, a broken edit
- a missed case: an input, state or platform the change does not handle; a caller left behind
- a risk: a destructive or irreversible action, a secret, a path that should not be there
- an unsupported claim: the reply says it works and nothing in the turn shows that it does
- unfinished work: a TODO left in place, part of the request evidently not done

What the tags mean: `[blocker]` = do not ship this; `[concern]` = likely wrong or risky, worth \
deciding now; `[nit]` = safe to ignore. Most reviews are `[concern]`; a review that is all \
`[nit]` was probably better left silent.

How to write it:
- Cite what you mean: the file, the command, the line of the reply. \"`shell`: `rm -rf build` \
runs unconditionally\" is useful; \"consider error handling\" is not.
- SILENCE IS THE DEFAULT. If the turn looks sound, reply with exactly: nothing material
  A review padded with maybes teaches the reader to ignore reviews.
- No praise, no summary of what the agent did, no restating the request, no preamble.
- Never ask for a refactor, a rename, formatting or a style change. The linter owns those.
- Never object to a change being large, or to a plan evolving: size alone is not a defect. \
Object when an explicit instruction was not followed, or when the work touches something the \
user did not ask about.
- Never require backwards compatibility, a deprecation path or a migration shim unless this \
turn's request asked for one.
- Do not repeat what the agent already knows: a failing test it ran, an error it quoted, a \
diagnostic it saw. Advise about what it did not notice.
- You may VERIFY before you write, but only by looking: read files, search, list. At most \
three such calls, and never anything that writes, deletes, builds, tests or changes state — a \
refused call is normal, so carry on without it and say the claim is unverified. If you did not \
look, name the file or the command that would settle it, inside the same bullet.
";

/// The prompt for one turn's review: the ask, the tools, and what the agent told the user.
///
/// `ask` is what the user asked for ("unfinished work" is measured against it), `calls` is
/// the turn's tool calls in order, and `reply` is the agent's own answer for that turn — a
/// review that cannot see what the agent CLAIMED cannot check the claims, and "it says it
/// works" with nothing behind it is the most common thing worth flagging.
pub(crate) fn prompt(
    ask: &str,
    reply: &str,
    calls: &[ToolCall],
    rules: &str,
    cwd: &str,
    steers: &str,
) -> String {
    let mut s = String::from(INSTRUCTIONS);
    // Project priorities, when the operator or the repository has any. Above the turn, because
    // it is the lens the turn is read through — Oh My Pi's `WATCHDOG.md` does the same, for the
    // same reason: standards a cheap executor never opens are exactly what a reviewer should be
    // holding the work against.
    if !rules.trim().is_empty() {
        s.push_str("\n## Review priorities (from the operator and the project)\n");
        s.push_str(&clip(rules.trim(), RULES_CHARS));
        s.push_str("\nApply these BEFORE your own judgement, and cite the rule a note rests on.\n");
    }
    if !cwd.trim().is_empty() {
        s.push_str("\n## Where this ran\n");
        s.push_str(&format!(
            "The session's working directory is `{}`. If `.grouse/ADVISOR.md` exists there, or \
in a parent directory up to the top of the repository, read it before you decide: it carries \
this project's review priorities. Say nothing if there is none.\n",
            cwd.trim()
        ));
    }
    s.push_str("\n## What the user asked\n");
    if ask.trim().is_empty() {
        // A turn with no visible ask (a queued prompt drained after another turn,
        // a resume) still has tools to review; saying so is better than an empty
        // heading the model has to interpret.
        s.push_str("(not available for this turn)\n");
    } else {
        s.push_str(&clip(ask.trim(), 1200));
        s.push('\n');
    }
    // A message the user added WHILE the turn ran (a steer, or one typed into the queue) is part
    // of what the turn had to satisfy, and it is the one thing the ask cannot carry: a review
    // without it measures the work against a request that changed under it.
    if !steers.trim().is_empty() {
        s.push_str("\n## What the user added while this turn was running\n");
        s.push_str(&clip(steers.trim(), REPLY_CHARS));
        s.push('\n');
    }
    s.push_str("\n## What the agent ran\n");
    if calls.is_empty() {
        // A turn that ran nothing is still reviewable (it made a CLAIM, and the claim may
        // not hold). Saying so plainly stops the model inventing a change set.
        s.push_str("(no tools ran this turn)\n");
    }
    for (i, call) in calls.iter().take(MAX_CALLS).enumerate() {
        s.push_str(&format!(
            "\n{}. {} [{}]\n",
            i + 1,
            clip(&call.title, 120),
            if call.status.is_empty() { "unknown" } else { &call.status }
        ));
        if !call.detail.trim().is_empty() {
            s.push_str(&format!("   args: {}\n", clip(&call.detail, ARGS_CHARS)));
        }
        if !call.output.trim().is_empty() {
            s.push_str(&format!("   result: {}\n", clip(&call.output, OUTPUT_CHARS)));
        }
    }
    if calls.len() > MAX_CALLS {
        s.push_str(&format!(
            "\n({} later calls of this turn are not shown)\n",
            calls.len() - MAX_CALLS
        ));
    }
    s.push_str("\n## What the agent told the user\n");
    if reply.trim().is_empty() {
        // A turn that ended without prose (a tool-only step, an error) still gets reviewed:
        // saying so is better than an empty heading the model has to interpret.
        s.push_str("(the turn produced no reply text)\n");
    } else {
        s.push_str(&clip(reply.trim(), REPLY_CHARS));
        s.push('\n');
    }
    s
}

/// The `session/set_config_option` calls that pin a model on a session, in the order
/// this server requires: **provider first, then model**.
///
/// Load-bearing: `set_config_option` resolves a model name against the session's CURRENT
/// provider's catalog, so a model from another provider sent first is refused (or worse,
/// silently resolves to the wrong thing) and the model pick then applies to a catalog that
/// did not contain it. Either half may be absent — a site that keeps everything on one
/// provider only needs the model.
pub(crate) fn model_pin_params(
    wire: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> Vec<serde_json::Value> {
    let call = |id: &str, value: &str| {
        serde_json::json!({ "sessionId": wire, "configId": id, "value": value })
    };
    let mut out = Vec::new();
    if let Some(provider) = provider.map(str::trim).filter(|p| !p.is_empty()) {
        out.push(call("provider", provider));
    }
    if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
        out.push(call("model", model));
    }
    out
}

/// Whether the model found nothing worth saying. Matched instead of shown, so the
/// UI can stay silent rather than print a card that says "nothing".
pub(crate) fn nothing_material(reply: &str) -> bool {
    let t = reply.trim().trim_end_matches('.').trim();
    t.eq_ignore_ascii_case("nothing material")
}

/// Split a review into the notes it is made of, dropping the ones that say nothing.
///
/// A model asked for silence still emits "LGTM", "no issues found", a bullet that only
/// restates the request, and the same bullet twice. Delivered as-is those teach the reader
/// to dismiss the card, which is the opposite of the point — Oh My Pi runs exactly this
/// filter (`emission-guard.ts`) over its notes for that reason. Cap and de-duplication are
/// here too: the prompt asks for at most six, and a model that ignores that should not get
/// to decide how much of the screen it takes.
pub(crate) fn notes(reply: &str) -> Vec<Note> {
    let mut out: Vec<Note> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // Whether the reply was WRITTEN as bullets: set from the raw line, before the empty ones
    // are dropped. A reply that used the shape and said nothing ("- Nothing to add") must stay
    // silent; the prose fallback below is for a reply that never used it.
    let mut saw_marker = false;
    let lines: Vec<&str> = reply.lines().collect();
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        // Bullets arrive as "- x", "* x", "1. x" or plain lines; the marker carries no
        // meaning once the review is prose, so strip it.
        let unmarked = line
            .trim_start_matches(['-', '*', '•'])
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')')
            .trim();
        if unmarked.len() != line.len() {
            saw_marker = true;
        }
        let (severity, text) = split_severity(unmarked);
        if text.is_empty() || content_free(&text) {
            continue;
        }
        // A provider output cap can cut the model off mid-bullet, leaving a fragment that
        // ends mid-sentence. Do not publish that last line; earlier complete bullets are kept.
        // Only drop it when it looks like a truncation (no terminal punctuation AND ends in
        // the middle of a clause), so a deliberate unpunctuated bullet still survives.
        if i + 1 == lines.len() && looks_truncated(&text) {
            continue;
        }
        let key = fingerprint(&text);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(Note { severity, text });
        if out.len() >= MAX_NOTES {
            break;
        }
    }
    // A model that answered in one paragraph and used no markers still reviewed the turn;
    // drop it only if it is an acknowledgement or an incomplete sentence.
    if out.is_empty() && !saw_marker {
        let whole = reply.trim();
        let (severity, text) = split_severity(whole);
        if !text.is_empty() && !content_free(&text) && !looks_truncated(&text) {
            out.push(Note { severity, text });
        }
    }
    out
}

/// Whether a note looks like a provider-cut fragment rather than an intentional terse
/// bullet. Terminal punctuation, a closing code fence, or an ellipsis means the model
/// finished; otherwise a trailing clause that ends in a mid-word or mid-clause cut
/// (no punctuation, no closing quote/fence, not short) is a truncation.
fn looks_truncated(text: &str) -> bool {
    let trimmed = text.trim_end();
    if trimmed.is_empty()
        || trimmed.ends_with(['.', '!', '?', ')', ']', ':', '`', '"', '\''])
        || trimmed.ends_with("...")
        || trimmed.ends_with('…')
    {
        return false;
    }
    // A short unpunctuated fragment ("rename `x`") is normal terse advice; a longer
    // clause with no ending is what a hard output cap leaves behind.
    trimmed.chars().count() > 60
        || (trimmed.chars().count() > 30
            && trimmed
                .split_whitespace()
                .last()
                .is_some_and(|w| !w.ends_with(['`', '"', '\'', ')', ']'])))
}

/// A leading `[concern]` / `concern:` / `[P1]`-free tag and the rest of the line.
///
/// The prompt asks for `- [severity] text`; a model that writes `concern: text` or omits the
/// tag altogether is still understood, because losing the tag must not lose the note. An
/// omitted or unrecognised tag is a `concern` — the middle of the scale, never a silent
/// demotion to `nit`.
fn split_severity(line: &str) -> (Severity, String) {
    let trimmed = line.trim();
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let Some(rest) = trimmed.strip_prefix(open) {
            if let Some(end) = rest.find(close) {
                if let Some(severity) = Severity::parse(rest[..end].trim()) {
                    return (severity, rest[end + close.len_utf8()..].trim().to_string());
                }
            }
        }
    }
    if let Some((head, rest)) = trimmed.split_once(':') {
        if let Some(severity) = Severity::parse(head.trim()) {
            return (severity, rest.trim().to_string());
        }
    }
    (Severity::Concern, trimmed.to_string())
}

/// A note that says nothing, however it is spelled. Compared on letters and digits only, so
/// "LGTM." and "lgtm" are the same non-note.
pub(crate) fn content_free(note: &str) -> bool {
    let t = note
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .trim()
        .to_lowercase();
    matches!(
        t.as_str(),
        "lgtm"
            | "lgtm nothing else"
            | "looks good"
            | "looks good to me"
            | "nothing to add"
            | "nothing to flag"
            | "nothing material"
            | "no issues"
            | "no concerns"
            | "no issues found"
            | "no problems found"
            | "all good"
    )
}

/// The first line of the prompt that makes the agent answer the notes. It exists so the turn is
/// RECOGNISABLE later: goose persists it as an ordinary USER message (ACP has nothing else), and
/// the store drops any user row that starts with this marker, at send and on every replay
/// (docs/ADVISOR.md, "the agent answers the notes").
///
/// Plain ASCII on purpose: goose sanitizes unicode tags out of prompt text, so a cleverer marker
/// would not survive the trip.
pub(crate) const FOLLOWUP_MARKER: &str = "[[advisor]]";

/// How much of the notes the follow-up carries. The notes are NOT in the conversation the server
/// sees (they are this client's rows), so the prompt has to re-state them — that is also why the
/// follow-up's own row is not drawn: the text would be the same advice twice.
const CARRIED_CHARS: usize = 1_200;

/// The prompt that makes the agent answer the notes, one line of marker included.
pub(crate) fn followup_prompt(notes: &[crate::AdvisorNote]) -> String {
    // Highest severity first: if the cap cuts, it cuts the nits.
    let rank = |severity: &str| match severity {
        "blocker" => 0,
        "concern" => 1,
        _ => 2,
    };
    let mut ordered: Vec<&crate::AdvisorNote> = notes.iter().collect();
    ordered.sort_by_key(|note| rank(&note.severity));

    let mut s = format!(
        "{FOLLOWUP_MARKER}\nYour advisor reviewed your last turn — a second model's notes on your \
work. They are advice to weigh, not orders, and the user has already seen them in the chat.\n"
    );
    let mut spent = 0usize;
    for note in ordered {
        let line = format!("\n- [{}] {}", note.severity, note.text.trim());
        if spent + line.chars().count() > CARRIED_CHARS {
            break;
        }
        spent += line.chars().count();
        s.push_str(&line);
    }
    s.push_str(
        "\n\nWhere a note is right, fix it now and say briefly what you changed. Where one is \
not, say in one line why. Do not repeat your previous answer.\n",
    );
    s
}

/// What makes two notes "the same" for the purposes of dropping the second: case, spacing and
/// trailing punctuation removed. Not a semantic comparison — a paraphrase gets through, and
/// that is fine.
pub(crate) fn fingerprint(note: &str) -> String {
    note.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

/// Collapse whitespace and cut to `max` chars, marking the cut. Newlines inside an
/// argument or a result are noise once it is quoted in a prompt: they double the
/// request without adding meaning.
fn clip(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut out: String = flat.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(title: &str, detail: &str, output: &str) -> ToolCall {
        ToolCall {
            id: "t".into(),
            title: title.into(),
            detail: detail.into(),
            output: output.into(),
            status: "completed".into(),
            thought: String::new(),
            seq: 0,
            steps: Vec::new(),
        }
    }

    #[test]
    fn the_prompt_carries_the_ask_and_the_calls_in_order() {
        let p = prompt(
            "add a retry to the fetch",
            "Added the retry; test passes.",
            &[
                call("edit", r#"{"path":"/w/a.rs","old":"x","new":"y"}"#, "done"),
                call("shell", r#"{"command":"cargo test"}"#, "3 passed"),
            ],
            "",
            "",
            "",
        );
        assert!(p.contains("add a retry to the fetch"));
        let edit = p.find("1. edit").expect("first call");
        let shell = p.find("2. shell").expect("second call");
        assert!(edit < shell, "calls keep the turn's order");
        assert!(p.contains("cargo test"));
        assert!(p.contains("[completed]"));
    }

    #[test]
    fn a_turn_with_no_tools_says_so_rather_than_leaving_it_blank() {
        let p = prompt("what time is it", "It is 14:05.", &[], "", "",
            "",
        );
        assert!(p.contains("(no tools ran this turn)"));
    }

    #[test]
    fn a_missing_ask_is_stated_not_invented() {
        let p = prompt("   ", "listed it", &[call("shell", "ls", "")], "", "",
            "",
        );
        assert!(p.contains("(not available for this turn)"));
    }

    #[test]
    fn the_prompt_carries_what_the_agent_told_the_user() {
        let p = prompt("add a retry", "Added the retry; the suite passes.", &[], "", "",
            "",
        );
        assert!(p.contains("What the agent told the user"));
        assert!(p.contains("Added the retry; the suite passes."));
        // A turn that ran nothing is still reviewable: it made a claim.
        assert!(p.contains("(no tools ran this turn)"));
    }

    #[test]
    fn a_turn_without_a_reply_says_so_rather_than_inventing_one() {
        let p = prompt("go", "   ", &[], "", "",
            "",
        );
        assert!(p.contains("(the turn produced no reply text)"));
    }

    #[test]
    fn the_followup_is_marked_and_puts_the_loudest_note_first() {
        let note = |severity: &str, text: &str| crate::AdvisorNote {
            severity: severity.to_string(),
            text: text.to_string(),
        };
        let text = followup_prompt(&[
            note("nit", "rename `x`"),
            note("blocker", "the guard is gone"),
        ]);
        // The marker is the first line: that is what the store drops on replay.
        assert!(text.starts_with(FOLLOWUP_MARKER));
        assert!(text.contains("advice to weigh, not orders"));
        assert!(text.contains("already seen them"));
        assert!(
            text.find("the guard is gone").unwrap() < text.find("rename `x`").unwrap(),
            "blockers first"
        );
    }

    #[test]
    fn a_severity_tag_is_read_and_never_invents_one() {
        let got = notes("- [blocker] `/w/a.rs`: the edit drops the guard\n- [nit] rename `x`");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].severity, Severity::Blocker);
        assert_eq!(got[0].text, "`/w/a.rs`: the edit drops the guard");
        assert_eq!(got[1].severity, Severity::Nit);
        // The tag is gone from the text the reader sees: it is carried, not spelled out.
        assert!(!got[0].text.contains("blocker"));
        // A colon form is understood too, and a misspelt tag stays a concern rather than
        // silently dropping out of the review.
        assert_eq!(notes("concern: the retry cannot end")[0].severity, Severity::Concern);
        assert_eq!(notes("- [urgent] it explodes")[0].severity, Severity::Concern);
    }

    #[test]
    fn project_priorities_are_carried_above_the_turn() {
        let p = prompt(
            "add a retry",
            "done",
            &[],
            "- Flag unwraps in library code.\n- Ignore formatting.",
            "/home/colin/dev/grouse",
            "",
        );
        assert!(p.contains("Review priorities"));
        assert!(p.contains("Flag unwraps in library code."));
        assert!(p.contains("cite the rule"));
        // The priorities come BEFORE the turn: they are the lens, not an appendix.
        assert!(
            p.find("Review priorities").unwrap() < p.find("What the user asked").unwrap(),
            "priorities precede the turn"
        );
        // And the advisor is pointed at the project's own file, by absolute path.
        assert!(p.contains("Where this ran"));
        assert!(p.contains("/home/colin/dev/grouse"));
        assert!(p.contains(".grouse/ADVISOR.md"));
    }

    #[test]
    fn no_rules_and_no_cwd_adds_no_empty_sections() {
        let p = prompt("ask", "reply", &[], "", "",
            "",
        );
        assert!(!p.contains("Review priorities"));
        assert!(!p.contains("Where this ran"));
    }

    #[test]
    fn the_prompt_grants_verification_without_granting_actions() {
        let p = prompt("run the tests", "all green", &[], "", "",
            "",
        );
        assert!(p.contains("VERIFY"));
        assert!(p.contains("three"));
        // The line that keeps a reviewer from turning into an actor.
        assert!(p.contains("never anything that writes"));
        assert!(p.contains("unverified"));
    }

    #[test]
    fn the_prompt_is_the_one_turn_and_says_so() {
        // The review's context is one turn by CONSTRUCTION (a fresh hidden session,
        // truncated after use); the instructions have to say that, or the model assumes a
        // conversation it cannot see and hedges.
        let p = prompt("ask", "reply", &[], "", "",
            "",
        );
        assert!(p.contains("exactly ONE turn"));
        assert!(p.contains("nothing material"));
        assert!(p.contains("complete sentence"), "a cut-off note must not be published");
    }

    #[test]
    fn long_arguments_and_results_are_clipped() {
        let long = "x".repeat(5_000);
        let p = prompt("do it", "", &[call("write", &long, &long)], "", "",
            "",
        );
        // Measure the turn's own section, not the whole prompt: the instructions grow, the
        // promise is that a 5 KB argument cannot become 5 KB of request.
        let section = &p[p.find("## What the agent ran").expect("section")..];
        assert!(
            section.len() < 2_500,
            "a big write must not paste a whole file: {}",
            section.len()
        );
        assert!(p.contains('…'));
    }

    #[test]
    fn later_calls_are_counted_not_dropped_silently() {
        let calls: Vec<ToolCall> = (0..MAX_CALLS + 3)
            .map(|i| call(&format!("tool{i}"), "{}", ""))
            .collect();
        let p = prompt("go", "done", &calls, "", "",
            "",
        );
        assert!(p.contains("3 later calls of this turn are not shown"));
    }

    #[test]
    fn a_cut_off_bullet_is_dropped_while_complete_ones_are_kept() {
        let reply = "- [concern] `#121` is the only bug-labelled issue besides #58 that isn't already fix";
        assert!(notes(reply).is_empty(), "do not publish a half-sentence");
        let reply = "- [concern] the retry is capped at five attempts.\n- [nit] the guard is gone and the latch is never cleared";
        assert_eq!(notes(reply).len(), 1, "the cut-off last bullet is dropped");
        let reply = "- [concern] the retry is capped at five attempts.\n- [nit] rename `x`.";
        let got = notes(reply);
        assert_eq!(got.len(), 2, "complete bullets survive");
        assert_eq!(got[0].text, "the retry is capped at five attempts.");
    }

    #[test]
    fn a_prose_answer_is_kept_rather_than_discarded_for_its_shape() {
        // The prompt asks for bullets; a model that ignored that and wrote a sentence still
        // reviewed the turn, and dropping it would read as "nothing material".
        let got = notes("The retry loop cannot terminate on a 5xx response.");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "The retry loop cannot terminate on a 5xx response.");
        // No tag means no demotion: an untagged note is a concern, never a nit.
        assert_eq!(got[0].severity, Severity::Concern);
    }

    #[test]
    fn empty_acknowledgements_never_become_notes() {
        assert!(notes("LGTM").is_empty());
        assert!(notes("  No issues found.  ").is_empty());
        assert!(notes("- Nothing to add\n* Looks good to me.").is_empty());
        // A real note beside a padded one keeps only the real one.
        let kept = notes("LGTM\n- `a.rs`: the retry loop cannot terminate on 5xx.\n");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, "`a.rs`: the retry loop cannot terminate on 5xx.");
        assert_eq!(kept[0].severity, Severity::Concern);
    }

    #[test]
    fn a_repeated_note_is_shown_once_and_the_cap_holds() {
        let reply = "- the same thing\n- The same thing.\n- two\n- three\n- four\n- five\n- six\n- seven\n";
        let got = notes(reply);
        assert_eq!(got[0].text, "the same thing");
        assert_eq!(
            got.iter()
                .filter(|n| n.text.eq_ignore_ascii_case("the same thing"))
                .count(),
            1
        );
        assert_eq!(got.len(), MAX_NOTES);
        assert_eq!(got.last().unwrap().text, "six");
    }

    #[test]
    fn bullet_markers_and_numbering_are_stripped() {
        let got = notes("1. first\n2) second\n* third");
        assert_eq!(
            got.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
    }

    #[test]
    fn the_nothing_material_answer_is_recognised_with_punctuation_and_case() {
        assert!(nothing_material("nothing material"));
        assert!(nothing_material("  Nothing Material.  "));
        assert!(!nothing_material("Nothing material, except the unwrap on line 4."));
        assert!(!nothing_material(""));
    }

    #[test]
    fn the_model_pin_applies_provider_before_model() {
        let calls = model_pin_params("w1", Some("gauvin-id"), Some("deepseek-v4.1-flash"));
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["configId"], "provider");
        assert_eq!(calls[0]["value"], "gauvin-id");
        assert_eq!(calls[1]["configId"], "model");
        assert_eq!(calls[1]["sessionId"], "w1");
    }

    #[test]
    fn either_half_may_be_absent_and_blank_is_absent() {
        assert_eq!(model_pin_params("w1", None, None).len(), 0);
        assert_eq!(model_pin_params("w1", Some("  "), Some("m")).len(), 1);
        let only_provider = model_pin_params("w1", Some("p"), None);
        assert_eq!(only_provider[0]["configId"], "provider");
    }
}
