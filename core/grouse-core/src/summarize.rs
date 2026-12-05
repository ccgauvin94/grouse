//! Model-written one-line labels for a step of tool calls.
//!
//! The transcript store derives a *provisional* label from the thinking that
//! opened a step (see `transcript::summarize`). This module is the rewrite: at
//! the end of a turn the core asks the model — on a hidden session, so the
//! request never appears in any chat — for one short line per step, and the
//! answer replaces the provisional label.
//!
//! The target register is an INTENTION, not a transcript of the reasoning: a chip
//! should read "Looking up the Yankees game time", not "The user is asking what
//! time the Yankees play". That is why the instruction forbids quoting the
//! thinking and asks for the step's purpose.
//!
//! Everything here is pure so it can be tested without a server; the plumbing
//! (hidden session, prompt, routing the reply) lives on `Core`/`Conn`.

/// Budget for a step's thinking. A phase spans many calls now, so its joined
/// thinking is long: sampling one line per burst shows the arc of the phase
/// instead of only its opening sentence.
const THOUGHT_CHARS: usize = 600;

/// Per-line cap while sampling (roughly one thinking burst).
const THOUGHT_LINE_CHARS: usize = 120;

/// One line per thinking burst, joined, within the budget. The joined thinking
/// of a phase is many paragraphs; the first 600 characters would be its opening
/// alone, which is what a chip label is supposed to improve on.
fn sample_thought(thought: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut total = 0usize;
    for line in thought.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let clipped: String = if line.chars().count() > THOUGHT_LINE_CHARS {
            format!(
                "{}…",
                line.chars().take(THOUGHT_LINE_CHARS - 1).collect::<String>()
            )
        } else {
            line.to_string()
        };
        total += clipped.chars().count() + 3; // the " | " separator
        parts.push(clipped);
        if total >= THOUGHT_CHARS {
            break;
        }
    }
    let joined = parts.join(" | ");
    if joined.chars().count() > THOUGHT_CHARS {
        format!("{}…", joined.chars().take(THOUGHT_CHARS - 1).collect::<String>())
    } else {
        joined
    }
}

/// Clip free text to `max` characters, with an ellipsis.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>().trim_end())
    } else {
        s.to_string()
    }
}

/// The instruction sent to the hidden summarizer session: one numbered item per
/// step, oldest first. `runs` is `(thinking, tool titles, narration)` and `ask`
/// is the turn's request.
pub(crate) fn prompt(runs: &[(String, Vec<String>, String)], ask: &str) -> String {
    // The wording is load-bearing: asked loosely, the model echoes the thinking
    // back verbatim ("The user is asking what time…"), which is no better than
    // the provisional label the store already derived. "Compress, never copy",
    // the purpose rule and worked examples are what make it write the intention.
    //
    // The ask and the narration are what let a label say "checking your calendar
    // for tomorrow" instead of naming a tool: the thinking sometimes only says
    // how ("I'll run the shell command"), while the request says why.
    let mut s = String::from(
        "You are labelling steps of your own earlier work for a chat UI, so a long tool \
         run reads as a few short steps instead of a wall of chips.\n",
    );
    if !ask.trim().is_empty() {
        s.push_str(&format!(
            "The user's request for this turn: {}\n",
            clip(ask.trim(), 300)
        ));
    }
    s.push_str(
        "Each numbered item is one step: the thinking that opened it, the tools it ran, and \
         the message you wrote just before it (if any).\n\
         Reply with ONE line per step, exactly \"<n>. <label>\", and nothing else.\n\
         A label names what the step SET OUT TO DO, in the voice of the agent doing it: at \
         most 6 words, usually starting with an -ing verb (\"Checking your calendar for \
         tomorrow\", \"Reconciling the 3pm conflict\", \"Updating the CLI wrapper\").\n\
         Name the goal that ties the step's calls together — if they serve one purpose, say \
         that purpose, not the individual calls.\n\
         Compress the thinking into that intention — never copy it, never quote it, never \
         start with \"The user\" or \"Thinking\" or \"Let me\".\n\n",
    );
    for (i, (thought, tools, narration)) in runs.iter().enumerate() {
        let t = sample_thought(thought);
        let tools = if tools.is_empty() {
            "(none)".to_string()
        } else {
            tools.join(", ")
        };
        let said = if narration.trim().is_empty() {
            "(nothing)".to_string()
        } else {
            clip(narration.trim(), 160)
        };
        s.push_str(&format!(
            "{}. thinking: {} | tools: {} | said: {}\n",
            i + 1,
            if t.trim().is_empty() { "(none)" } else { t.trim() },
            tools,
            said
        ));
    }
    s
}

/// Whether a parsed reply labels every run exactly once. Labels are matched to
/// runs by position, so a reply that skips, merges or renumbers an item would
/// put a line on the wrong chip; the caller then keeps the provisional labels.
pub(crate) fn covers(n: usize, labels: &[(usize, String)]) -> bool {
    if n == 0 || labels.len() != n {
        return false;
    }
    let mut seen = vec![false; n];
    for (number, _) in labels {
        if *number == 0 || *number > n || seen[*number - 1] {
            return false;
        }
        seen[*number - 1] = true;
    }
    seen.iter().all(|s| *s)
}

/// Pull `<n>. <label>` lines out of the model's reply, in the order it wrote
/// them. Lenient by design: prose, blank lines and bullets are ignored, and the
/// caller keeps the provisional label wherever the reply does not cover a run.
pub(crate) fn parse_labels(reply: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for line in reply.lines() {
        let line = line.trim().trim_start_matches(['-', '*']).trim();
        let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let rest = line[digits.len()..].trim_start_matches(['.', ')', ':', ' ']).trim();
        let Ok(n) = digits.parse::<usize>() else { continue };
        let label = clean_label(rest);
        if n > 0 && !label.is_empty() {
            out.push((n, label));
        }
    }
    out
}

/// A label as a chip wants it: one line, no quoting, no trailing full stop, capped.
fn clean_label(s: &str) -> String {
    let s = s.split('\n').next().unwrap_or("").trim();
    let s = s.trim_matches(['"', '\'', '`']).trim();
    let s = s.trim_end_matches(['.', ' ', '…']).trim();
    if s.chars().count() > 90 {
        format!("{}…", s.chars().take(89).collect::<String>().trim_end())
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_numbers_every_run_and_carries_its_tools() {
        let runs = vec![
            (
                "Let me look up the charging issue.".to_string(),
                vec!["kagi_search".into()],
                String::new(),
            ),
            (
                "Now check the todo.".to_string(),
                vec!["Read".into(), "Bash".into()],
                "Checking the todo next.".to_string(),
            ),
        ];
        let p = prompt(&runs, "what time is the game");
        assert!(
            p.contains("1. thinking: Let me look up the charging issue. | tools: kagi_search | said: (nothing)"),
            "{p}"
        );
        assert!(
            p.contains("2. thinking: Now check the todo. | tools: Read, Bash | said: Checking the todo next."),
            "{p}"
        );
        assert!(p.contains("The user's request for this turn: what time is the game"), "{p}");
        assert!(p.contains("exactly \"<n>. <label>\""));
        // The register is the point: an intention, in the agent's own voice.
        assert!(p.contains("Checking your calendar for tomorrow"), "{p}");
        assert!(p.contains("never start with \"The user\""), "{p}");
    }

    #[test]
    fn a_run_with_no_tools_says_so() {
        let p = prompt(&[("Hmm.".to_string(), Vec::new(), String::new())], "");
        assert!(p.contains("| tools: (none)"), "{p}");
        // No ask means no line about it, not an empty one.
        assert!(!p.contains("The user's request"), "{p}");
    }

    #[test]
    fn a_long_burst_is_cut_per_line() {
        let p = prompt(
            &[
                ("x".repeat(THOUGHT_LINE_CHARS + 50), vec!["Read".into()], String::new()),
            ],
            "",
        );
        assert!(p.contains('…'), "{p}");
        assert!(
            p.contains(&format!("{}…", "x".repeat(THOUGHT_LINE_CHARS - 1))),
            "{p}"
        );
    }

    #[test]
    fn a_phase_shows_one_line_per_burst() {
        // A phase's thinking is many paragraphs; the label has to see the arc of
        // the phase, not just the sentence it opened with.
        let thought = format!("{}\n{}\n{}", "a".repeat(50), "b".repeat(50), "c".repeat(50));
        let p = prompt(&[(thought, vec!["Read".into()], String::new())], "");
        assert!(p.contains("aaa") && p.contains("bbb") && p.contains("ccc"), "{p}");
    }

    #[test]
    fn a_reply_must_cover_every_run_exactly_once() {
        assert!(covers(2, &[(1, "a".into()), (2, "b".into())]));
        assert!(!covers(2, &[(1, "a".into())]));
        // Out-of-order numbering is still complete coverage.
        assert!(covers(2, &[(2, "b".into()), (1, "a".into())]));
        assert!(!covers(2, &[(1, "a".into()), (1, "b".into())]));
        assert!(!covers(2, &[(1, "a".into()), (3, "b".into())]));
        assert!(!covers(0, &[]));
    }

    #[test]
    fn labels_parse_numbered_lines_and_ignore_prose() {
        let reply = "Here you go:\n1. Look up the charging issue\n2) Check the todo\n\n\
                     That should do it.";
        assert_eq!(
            parse_labels(reply),
            vec![
                (1, "Look up the charging issue".to_string()),
                (2, "Check the todo".to_string()),
            ]
        );
    }

    #[test]
    fn bullets_and_quotes_and_full_stops_are_stripped() {
        assert_eq!(
            parse_labels("- 3. \"Read the page.\""),
            vec![(3, "Read the page".to_string())]
        );
        assert_eq!(parse_labels("1. Look it up…"), vec![(1, "Look it up".to_string())]);
    }

    #[test]
    fn an_empty_or_unhelpful_reply_yields_nothing() {
        assert!(parse_labels("").is_empty());
        assert!(parse_labels("I cannot help with that.").is_empty());
        assert!(parse_labels("1.\n2. ").is_empty());
    }

    #[test]
    fn a_label_is_capped() {
        let long = format!("1. {}", "y".repeat(200));
        let labels = parse_labels(&long);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].1.chars().count(), 90);
    }
}
