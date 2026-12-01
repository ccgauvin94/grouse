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

/// How many notes one review may carry. Six is what a reader acts on; the model is told the
/// same number, and this is the enforcement (a seventh bullet is dropped, not shown).
const MAX_NOTES: usize = 6;

/// How many calls one review covers. A turn can loop for dozens of steps; a review
/// of the first N is worth more than a request the model truncates itself.
const MAX_CALLS: usize = 24;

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

Say what the turn got wrong or left undone, in at most six short bullets, most important \
first:
- a defect: a logic error, a wrong condition, an off-by-one, an unhandled failure, a broken edit
- a missed case: an input, state or platform the change does not handle; a caller left behind
- a risk: a destructive or irreversible action, a secret, a path that should not be there
- an unsupported claim: the reply says it works and nothing in the turn shows that it does
- unfinished work: a TODO left in place, part of the request evidently not done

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
- You cannot run anything. When something is only settled by looking, name the file or the \
command that would settle it, inside the same bullet.
";

/// The prompt for one turn's review: the ask, the tools, and what the agent told the user.
///
/// `ask` is what the user asked for ("unfinished work" is measured against it), `calls` is
/// the turn's tool calls in order, and `reply` is the agent's own answer for that turn — a
/// review that cannot see what the agent CLAIMED cannot check the claims, and "it says it
/// works" with nothing behind it is the most common thing worth flagging.
pub(crate) fn prompt(ask: &str, reply: &str, calls: &[ToolCall]) -> String {
    let mut s = String::from(INSTRUCTIONS);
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
pub(crate) fn notes(reply: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // Whether the reply was WRITTEN as bullets: set from the raw line, before the empty ones
    // are dropped. A reply that used the shape and said nothing ("- Nothing to add") must stay
    // silent; the prose fallback below is for a reply that never used it.
    let mut saw_marker = false;
    for raw in reply.lines() {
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
        let line = unmarked;
        if line.is_empty() || content_free(line) {
            continue;
        }
        let key = fingerprint(line);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(line.to_string());
        if out.len() >= MAX_NOTES {
            break;
        }
    }
    // A model that answered in one paragraph and used no markers still reviewed the turn;
    // drop it only if it is an acknowledgement. Silence is the model's call, not the
    // formatter's.
    if out.is_empty() && !saw_marker {
        let whole = reply.trim();
        if !whole.is_empty() && !content_free(whole) && !nothing_material(whole) {
            out.push(whole.to_string());
        }
    }
    out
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

/// What makes two notes "the same" for the purposes of dropping the second: case, spacing and
/// trailing punctuation removed. Not a semantic comparison — a paraphrase gets through, and
/// that is fine.
fn fingerprint(note: &str) -> String {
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
        let p = prompt("what time is it", "It is 14:05.", &[]);
        assert!(p.contains("(no tools ran this turn)"));
    }

    #[test]
    fn a_missing_ask_is_stated_not_invented() {
        let p = prompt("   ", "listed it", &[call("shell", "ls", "")]);
        assert!(p.contains("(not available for this turn)"));
    }

    #[test]
    fn the_prompt_carries_what_the_agent_told_the_user() {
        let p = prompt("add a retry", "Added the retry; the suite passes.", &[]);
        assert!(p.contains("What the agent told the user"));
        assert!(p.contains("Added the retry; the suite passes."));
        // A turn that ran nothing is still reviewable: it made a claim.
        assert!(p.contains("(no tools ran this turn)"));
    }

    #[test]
    fn a_turn_without_a_reply_says_so_rather_than_inventing_one() {
        let p = prompt("go", "   ", &[]);
        assert!(p.contains("(the turn produced no reply text)"));
    }

    #[test]
    fn the_prompt_is_the_one_turn_and_says_so() {
        // The review's context is one turn by CONSTRUCTION (a fresh hidden session,
        // truncated after use); the instructions have to say that, or the model assumes a
        // conversation it cannot see and hedges.
        let p = prompt("ask", "reply", &[]);
        assert!(p.contains("exactly ONE turn"));
        assert!(p.contains("nothing material"));
    }

    #[test]
    fn long_arguments_and_results_are_clipped() {
        let long = "x".repeat(5_000);
        let p = prompt("do it", "", &[call("write", &long, &long)]);
        assert!(p.len() < 4_000, "a big write must not paste a whole file: {}", p.len());
        assert!(p.contains('…'));
    }

    #[test]
    fn later_calls_are_counted_not_dropped_silently() {
        let calls: Vec<ToolCall> = (0..MAX_CALLS + 3)
            .map(|i| call(&format!("tool{i}"), "{}", ""))
            .collect();
        let p = prompt("go", "done", &calls);
        assert!(p.contains("3 later calls of this turn are not shown"));
    }

    #[test]
    fn a_prose_answer_is_kept_rather_than_discarded_for_its_shape() {
        // The prompt asks for bullets; a model that ignored that and wrote a sentence still
        // reviewed the turn, and dropping it would read as "nothing material".
        let got = notes("The retry loop cannot terminate on a 5xx response.");
        assert_eq!(got, vec!["The retry loop cannot terminate on a 5xx response."]);
    }

    #[test]
    fn empty_acknowledgements_never_become_notes() {
        assert!(notes("LGTM").is_empty());
        assert!(notes("  No issues found.  ").is_empty());
        assert!(notes("- Nothing to add\n* Looks good to me.").is_empty());
        // A real note beside a padded one keeps only the real one.
        assert_eq!(
            notes("LGTM\n- `a.rs`: the retry loop cannot terminate on 5xx\n"),
            vec!["`a.rs`: the retry loop cannot terminate on 5xx".to_string()]
        );
    }

    #[test]
    fn a_repeated_note_is_shown_once_and_the_cap_holds() {
        let reply = "- the same thing\n- The same thing.\n- two\n- three\n- four\n- five\n- six\n- seven\n";
        let got = notes(reply);
        assert_eq!(got[0], "the same thing");
        assert_eq!(got.iter().filter(|n| n.eq_ignore_ascii_case("the same thing")).count(), 1);
        assert_eq!(got.len(), MAX_NOTES);
        assert_eq!(got.last().unwrap(), "six");
    }

    #[test]
    fn bullet_markers_and_numbering_are_stripped() {
        assert_eq!(notes("1. first\n2) second\n* third"), vec!["first", "second", "third"]);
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
