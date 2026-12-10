//! Notification policy — the ONE implementation every client shares.
//!
//! Clients differ in three things and nothing else: *transport* (Android's
//! UnifiedPush connector, the desktop's D-Bus `Connector2`), *rendering*
//! (`NotificationCompat` vs `org.freedesktop.Notifications`), and what their
//! platform knows about the user's attention. Everything decidable lives here, so a
//! sender's payload behaves the same on the phone and on the desktop — before this,
//! the envelope parser and the show/don't-show rule existed once per client and had
//! already drifted (the phone stayed quiet for an unfocused app, the desktop did not;
//! only the phone knew which session it had armed).
//!
//! Nothing here touches the network or the OS: it is pure policy over a payload a
//! client already received, which is what makes it testable and shareable.

use serde::{Deserialize, Serialize};

/// What a push is: a finished-turn nudge, a proactive briefing, or a piece of
/// handed-over work that has stopped and is waiting for a look.
///
/// `Tasks` exists because those three land in different places. A turn wants the
/// conversation, a briefing wants the assistant thread, and a task wants My Day —
/// where its result line and the rest of the thread already are. A sender that does
/// not know about it (or an older one) posts `briefing`, which is still a correct
/// notification; only the deep link is lost.
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PushKind {
    Turn,
    Briefing,
    Tasks,
}

/// A decoded push envelope. Senders produce `{type,session,text}` JSON; anything
/// that is not a JSON object is a briefing whose text is the raw body (the oldest
/// senders posted bare text). An envelope that carries no text has an EMPTY `text`
/// (which [`decide_notify_run`] never shows), except a `turn`, whose text a sender
/// may leave out: that one carries [`TURN_WITHOUT_TEXT`].
#[derive(uniffi::Record, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PushEnvelope {
    pub kind: PushKind,
    /// Sender-supplied and UNTRUSTED. `parse_push` keeps it for `Turn` only; a
    /// briefing or task has no conversation to answer, so its `session` is dropped
    /// at the boundary. Clients must NOT use this as a notification's Reply
    /// destination — use [`NotifyDecision::reply_session`], which the core has
    /// checked against a session this client actually armed or announced.
    pub session_id: Option<String>,
    pub text: String,
    /// The run this turn ended, when the sender knows it. Goose's hook payload
    /// has no run id, so older senders leave this empty; clients that watched
    /// the turn end can supply it on the context side instead (see
    /// [`decide_notify_run`]). Optional with a default so existing callers and
    /// JSON payloads stay valid.
    #[serde(default)]
    #[uniffi(default)]
    pub run_id: Option<String>,
}

/// What the client knows when a payload arrives.
#[derive(uniffi::Record, Clone, Debug, Serialize, Deserialize)]
pub struct NotifyContext {
    /// True when the user is looking at this client right now — Android: the app is
    /// in the foreground; desktop: the window is active. Each platform defines
    /// "visible" for itself; the policy only needs the answer.
    pub app_visible: bool,
    /// The session this client last sent a turn to, when it tracks one.
    pub armed_session: Option<String>,
    /// The session's title, when the client knows it (the desktop's sidebar does; a
    /// push delivered to a sleeping phone carries ids only). Used as the notification's
    /// summary so "Daily Digest" beats "Grouse replied" wherever it is available.
    pub session_title: Option<String>,
        /// The session and age of the last notification THIS client showed for a finished
    /// turn. The two delivery paths overlap by design (a live connection sees the turn
    /// end; the operator's sender pushes for the same turn), so the same event would be
    /// announced twice. Session alone is NOT enough: a genuine second turn in the same
    /// chat inside the window must still be announced. Pair it with a run id through
    /// [`decide_notify_run`]; without a run id only a short burst is suppressed.
    pub announced_session: Option<String>,
    pub announced_secs_ago: Option<u32>,
    /// True when a finished turn the client did NOT start is still worth announcing —
    /// a single-client desktop, where any turn is effectively yours. False on the
    /// phone: a push can arrive for work another client (or a scheduled run) started,
    /// and buzzing for it is noise; the phone only announces turns it armed.
    pub announce_any_turn: bool,
    /// The owner of the roam peer this client armed, when `armed_session` is a
    /// `roam:<label>:<id>` id. Pass the BARE label (`nas`), not the session id; a
    /// `roam:`-prefixed value is also accepted. The id's label is written by the
    /// sender, so a roam turn is never replyable (and on the strict gate never
    /// shown) without this matching declaration. uniffi: `armedOwner`; C ABI JSON:
    /// `armed_owner`. Optional/defaulted so older callers and JSON payloads stay valid.
    #[serde(default)]
    #[uniffi(default)]
    pub armed_owner: Option<String>,
}

/// Whether to show anything, with what wording, and where a Reply goes. Wording
/// lives here too: the two clients used to say different things for the same event.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotifyDecision {
    pub show: bool,
    pub summary: String,
    pub body: String,
    /// The ONLY valid destination for a notification's Reply action, and the
    /// answer to the push-destination spoof in QUALITY_AUDIT §2. The core fills
    /// this for a `Turn` whose session was verified against a session THIS client
    /// armed or announced; it is `None` for every briefing, every task, and every
    /// turn it cannot verify. CLIENT AGENTS: wire Reply from this field, never
    /// from `PushEnvelope.session_id`. Over the C ABI the JSON key is
    /// `reply_session` (`null` when not replyable); uniffi exposes `replySession`.
    #[serde(default)]
    #[uniffi(default)]
    pub reply_session: Option<String>,
}

impl NotifyDecision {
    fn hidden() -> Self {
        Self {
            show: false,
            summary: String::new(),
            body: String::new(),
            reply_session: None,
        }
    }
}

/// The body of a `turn` push whose sender left the text out. The envelope allows
/// that: a server-side hook sees the turn end but never the transcript.
pub const TURN_WITHOUT_TEXT: &str = "The reply is ready.";

/// Decode a push body. Never fails: an unparseable body is a briefing carrying the
/// raw text, because a sender that got the envelope wrong should still reach the user.
///
/// The raw body stands in for the text ONLY when the body is not an envelope at all
/// (not JSON, not an object, or an object naming neither `type` nor `text`). It used
/// to stand in for any empty `text` too, so `{"type":"notify","text":""}` was shown
/// with that JSON as its message, and the "empty text is not a notification" rule in
/// [`decide_notify_run`] could never fire for a pushed envelope (measured on a phone,
/// 2026-12-09).
#[uniffi::export]
pub fn parse_push(raw: &str) -> PushEnvelope {
    let trimmed = raw.trim();
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return briefing(trimmed),
    };
    let Some(obj) = value.as_object() else {
        return briefing(trimmed);
    };
    let kind = obj.get("type").and_then(serde_json::Value::as_str);
    if kind.is_none() && !obj.contains_key("text") {
        return briefing(trimmed);
    }
    let said = obj
        .get("text")
        .and_then(serde_json::Value::as_str)
        .filter(|t| !t.trim().is_empty());
    let text = match (said, kind) {
        (Some(text), _) => text.to_string(),
        (None, Some("turn")) => TURN_WITHOUT_TEXT.to_string(),
        (None, _) => String::new(),
    };
    let session_id = obj
        .get("session")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    // Accept the three shapes a sender plausibly uses. A missing/blank run id is
    // valid: it just narrows the dedupe to a tight same-session burst.
    let run_id = obj
        .get("runId")
        .or_else(|| obj.get("run_id"))
        .or_else(|| obj.get("_meta").and_then(|m| m.get("goose")).and_then(|g| g.get("activeRunId")))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match obj.get("type").and_then(serde_json::Value::as_str) {
        Some("turn") => {
            PushEnvelope { kind: PushKind::Turn, session_id, text, run_id }
        }
        // Both spellings: a sender writing one item should not have to know whether the
        // type names the family or the row. A task is addressed to My Day, not to a
        // conversation, so a sender-supplied `session` is dropped here as well as in
        // `NotifyDecision::reply_session`: an old client that still reads
        // `session_id` cannot turn it into a Reply target either.
        Some("task") | Some("tasks") => {
            PushEnvelope { kind: PushKind::Tasks, session_id: None, text, run_id }
        }
        // A briefing goes to the assistant thread / app, never to a chat. Same reason:
        // the `session` field of a POST to the UP endpoint is not a destination the
        // sender is allowed to choose.
        _ => PushEnvelope { kind: PushKind::Briefing, session_id: None, text, run_id },
    }
}

/// How long after announcing a turn a push with a MATCHING run id is still considered
/// the same event. The hook fires at turn end and the connection sees the same end within
/// seconds, so this only has to absorb that skew — not a whole conversation.
const SAME_TURN_WINDOW_SECS: u32 = 120;

/// Without a run id on either side, only two announcements this close together can
/// be the same turn. A genuine second turn in the same chat is usually seconds apart
/// too, but a 120 s blanket suppression swallowed it whenever the user replied fast.
const SAME_TURN_BURST_SECS: u32 = 15;

fn already_announced(
    envelope: &PushEnvelope,
    ctx: &NotifyContext,
    announced_run: Option<&str>,
) -> bool {
    let Some(session) = envelope.session_id.as_deref() else { return false };
    if ctx.announced_session.as_deref() != Some(session) {
        return false;
    }
    let Some(secs) = ctx.announced_secs_ago else { return false };
    if secs > SAME_TURN_WINDOW_SECS {
        return false;
    }
    match (envelope.run_id.as_deref(), announced_run) {
        // Both sides know the run: identity, not recency, decides. A second run
        // in the same session is a second notification even one second later.
        (Some(run), Some(announced)) => run == announced,
        // One side lacks an id (older sender, or a caller of the legacy
        // `decide_notify`): keep only the short burst suppression.
        _ => secs <= SAME_TURN_BURST_SECS,
    }
}

/// A `roam:<label>:<id>` id is a CLIENT-side namespace: the label is added by this
/// app, not by the server, and the push author can write any id it likes. A reply
/// must never be routed by such an id unless the client declared which peer it
/// armed. Accept both a bare label (`nas`) and the prefixed form (`roam:nas`) from
/// the caller; match by prefix so a nested label (`home:nas`) is accepted when the
/// caller declares it, while an undeclared one is rejected.
fn roam_owner_matches(session: &str, armed_owner: Option<&str>) -> bool {
    let Some(rest) = session.strip_prefix("roam:") else {
        return true;
    };
    let Some(owner) = armed_owner.map(str::trim).filter(|o| !o.is_empty()) else {
        return false;
    };
    let owner = owner.strip_prefix("roam:").unwrap_or(owner);
    let Some(raw_id) = rest.strip_prefix(owner).and_then(|r| r.strip_prefix(':')) else {
        return false;
    };
    !raw_id.is_empty()
}

fn briefing(text: &str) -> PushEnvelope {
    PushEnvelope {
        kind: PushKind::Briefing,
        session_id: None,
        text: text.to_string(),
        run_id: None,
    }
}

/// The show/don't-show rule, shared by push delivery and by the in-session paths
/// (a client that watched a turn end constructs a `Turn` envelope from what it has
/// and asks the same question).
///
/// Legacy entry point: callers that can name the run should use
/// [`decide_notify_run`], which suppresses only the SECOND delivery of that run.
#[uniffi::export]
pub fn decide_notify(envelope: PushEnvelope, ctx: NotifyContext) -> NotifyDecision {
    decide_notify_run(envelope, ctx, None)
}

/// As [`decide_notify`], but with the run id the client announced last time
/// (its live `activeRunId` at the moment it showed the notification). Pass it
/// alongside [`PushEnvelope::run_id`] so two turns in the same chat are not
/// mistaken for one; either id may be absent, in which case only a short
/// same-session burst is suppressed. This is the real implementation:
/// [`decide_notify`] is the compatibility wrapper with no announced run id.
#[uniffi::export]
pub fn decide_notify_run(
    envelope: PushEnvelope,
    ctx: NotifyContext,
    announced_run: Option<String>,
) -> NotifyDecision {
    // The user is looking at the conversation: the UI already shows this.
    if ctx.app_visible {
        return NotifyDecision::hidden();
    }
    if envelope.text.is_empty() {
        // Nothing to say — an empty payload is a sender bug, not a notification.
        return NotifyDecision::hidden();
    }
    match envelope.kind {
        PushKind::Turn => {
            // Both paths can see the same turn end; the first one to announce wins.
            if already_announced(&envelope, &ctx, announced_run.as_deref()) {
                return NotifyDecision::hidden();
            }
            // Attribution: a turn can only be announced when this client can call it
            // its own. A client that does not announce unattributed turns (the phone)
            // needs an armed session that matches; one that does (the desktop) still
            // narrows to the armed session when it has one.
            let session = envelope.session_id.as_deref().filter(|s| !s.is_empty());
            match (ctx.armed_session.as_deref(), ctx.announce_any_turn) {
                (Some(armed), _) if session != Some(armed) => {
                    return NotifyDecision::hidden()
                }
                (None, false) => return NotifyDecision::hidden(),
                _ => {}
            }
            // A roam id names a peer as well as a chat, and neither part came from
            // this client. Without a declared, matching owner the push is rejected.
            if session.is_some_and(|s| !roam_owner_matches(s, ctx.armed_owner.as_deref())) {
                return NotifyDecision::hidden();
            }
            // A notification may still be worth showing on a single-client desktop
            // that armed nothing (announce_any_turn), but the sender's session id is
            // not evidence of anything. A Reply is only wired when the id matches a
            // session THIS client named: armed now, or announced by its own live path.
            let reply_session = session
                .filter(|s| {
                    [ctx.armed_session.as_deref(), ctx.announced_session.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|known| known == *s)
                })
                .map(str::to_owned);
            NotifyDecision {
                show: true,
                summary: ctx
                    .session_title
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Grouse replied".to_string()),
                body: envelope.text,
                reply_session,
            }
        }
        PushKind::Briefing => NotifyDecision {
            show: true,
            summary: "Grouse briefing".to_string(),
            body: envelope.text,
            reply_session: None,
        },
        // Handed-over work that stopped. It is proactive like a briefing (no armed
        // session, no attribution question) but named for what it is, because the tap
        // goes somewhere else: the tab that carries the row and its result. Neither
        // kind is a reply: their envelope `session` is sender-supplied and is not a
        // destination this app will ever put on a notification.
        PushKind::Tasks => NotifyDecision {
            show: true,
            summary: "Grouse · ready for a look".to_string(),
            body: envelope.text,
            reply_session: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(visible: bool, armed: Option<&str>) -> NotifyContext {
        // Desktop-like by default: announces turns it did not arm.
        NotifyContext {
            app_visible: visible,
            armed_session: armed.map(str::to_owned),
            session_title: None,
            announced_session: None,
            announced_secs_ago: None,
            announce_any_turn: true,
            armed_owner: None,
        }
    }

    fn phone_ctx(visible: bool, armed: Option<&str>) -> NotifyContext {
        NotifyContext {
            app_visible: visible,
            armed_session: armed.map(str::to_owned),
            session_title: None,
            announced_session: None,
            announced_secs_ago: None,
            announce_any_turn: false,
            armed_owner: None,
        }
    }

    #[test]
    fn parses_the_envelope() {
        let e = parse_push(r#"{"type":"turn","session":"s1","text":"done"}"#);
        assert_eq!(e.kind, PushKind::Turn);
        assert_eq!(e.session_id.as_deref(), Some("s1"));
        assert_eq!(e.text, "done");

        let b = parse_push(r#"{"type":"notify","text":"brief"}"#);
        assert_eq!(b.kind, PushKind::Briefing);
        assert_eq!(b.session_id, None);
        assert_eq!(b.text, "brief");
    }

    #[test]
    fn a_task_push_parses_and_names_itself() {
        // The payload a sender posts when handed-over work stops. It is proactive like a
        // briefing — no armed session, no attribution question — but it must be
        // distinguishable, because the tap goes to My Day rather than to a conversation.
        for raw in [
            r#"{"type":"task","text":"12 slides, needs your eye"}"#,
            r#"{"type":"tasks","text":"12 slides, needs your eye"}"#,
        ] {
            let e = parse_push(raw);
            assert_eq!(e.kind, PushKind::Tasks, "{raw}");
            assert_eq!(e.text, "12 slides, needs your eye");
            let d = decide_notify(e, phone_ctx(false, None));
            assert!(d.show);
            assert_eq!(d.summary, "Grouse · ready for a look");
            assert_eq!(d.body, "12 slides, needs your eye");
        }
        // …and the shared rule still applies: looking at the app is not interrupted.
        let e = parse_push(r#"{"type":"task","text":"x"}"#);
        assert!(!decide_notify(e, phone_ctx(true, None)).show);
    }

    #[test]
    fn a_task_push_parses_both_ways_and_is_announced_as_work() {
        // A sender naming one item or the family says the same thing: work stopped and
        // is waiting for a look. It must not fall through to `Briefing`, because the tap
        // goes to My Day rather than the assistant thread.
        for body in [
            r#"{"type":"task","text":"7 reminders drafted"}"#,
            r#"{"type":"tasks","text":"7 reminders drafted"}"#,
        ] {
            let e = parse_push(body);
            assert_eq!(e.kind, PushKind::Tasks, "{body}");
            assert_eq!(e.text, "7 reminders drafted");
        }
        let d = decide_notify(
            parse_push(r#"{"type":"task","text":"7 reminders drafted"}"#),
            phone_ctx(false, None),
        );
        // Announced without an armed session: a task is not a reply, so the phone's
        // "only buzz for turns I started" rule does not apply to it.
        assert!(d.show);
        assert_eq!(d.summary, "Grouse · ready for a look");
        assert_eq!(d.body, "7 reminders drafted");
        // Looking at the app still wins — the tab shows the row itself.
        assert!(!decide_notify(
            parse_push(r#"{"type":"task","text":"x"}"#),
            phone_ctx(true, None),
        )
        .show);
    }

    #[test]
    fn unparseable_bodies_still_reach_the_user() {
        // A sender that posted bare text (the oldest ones did) is a briefing.
        let e = parse_push("plain sentence");
        assert_eq!(e.kind, PushKind::Briefing);
        assert_eq!(e.text, "plain sentence");

        // Broken JSON keeps the raw body rather than dropping the message.
        let e = parse_push(r#"{"type":"turn","text":"#);
        assert_eq!(e.kind, PushKind::Briefing);
        assert_eq!(e.text, r#"{"type":"turn","text":"#);

        // A JSON object that is not an envelope (no `type`, no `text`) is a sender
        // that got it wrong: the raw body still reaches the user.
        let e = parse_push(r#"{"message":"hello"}"#);
        assert_eq!(e.kind, PushKind::Briefing);
        assert_eq!(e.text, r#"{"message":"hello"}"#);
    }

    /// A turn's text is optional (a server-side hook never sees the transcript), so
    /// a turn without one is still announced, with a line that says what happened.
    /// It used to carry the raw JSON as its message.
    #[test]
    fn a_turn_without_text_is_announced_with_a_plain_line() {
        for raw in [
            r#"{"type":"turn","session":"s1"}"#,
            r#"{"type":"turn","session":"s1","text":""}"#,
            r#"{"type":"turn","session":"s1","text":"  "}"#,
        ] {
            let e = parse_push(raw);
            assert_eq!(e.kind, PushKind::Turn, "{raw}");
            assert_eq!(e.text, TURN_WITHOUT_TEXT, "{raw}");
            let d = decide_notify(e, phone_ctx(false, Some("s1")));
            assert!(d.show, "{raw}");
            assert_eq!(d.body, TURN_WITHOUT_TEXT, "{raw}");
        }
    }

    /// A briefing or a task with nothing to say is a sender bug, not a notification.
    /// The raw JSON used to be shown as the message instead.
    #[test]
    fn a_briefing_or_task_without_text_is_not_shown() {
        for raw in [
            r#"{"type":"notify","text":""}"#,
            r#"{"type":"notify"}"#,
            r#"{"type":"notify","text":"   "}"#,
            r#"{"type":"task","text":""}"#,
            r#"{"type":"tasks"}"#,
            r#"{"text":""}"#,
        ] {
            let e = parse_push(raw);
            assert_eq!(e.text, "", "{raw}");
            assert!(!decide_notify(e, phone_ctx(false, None)).show, "{raw}");
        }
    }

    #[test]
    fn a_visible_client_is_never_notified() {
        let e = parse_push(r#"{"type":"notify","text":"x"}"#);
        assert!(!decide_notify(e, ctx(true, None)).show);
    }

    #[test]
    fn armed_sessions_gate_turn_nudges_only() {
        let turn = parse_push(r#"{"type":"turn","session":"mine","text":"done"}"#);
        assert!(decide_notify(turn.clone(), ctx(false, Some("mine"))).show);

        let other = parse_push(r#"{"type":"turn","session":"theirs","text":"done"}"#);
        assert!(!decide_notify(other, ctx(false, Some("mine"))).show);

        // Without an armed session (single-client desktop) every turn is ours.
        assert!(decide_notify(turn, ctx(false, None)).show);

        // A briefing is never gated by the armed session: it is addressed to you.
        let brief = parse_push(r#"{"type":"notify","text":"brief"}"#);
        assert!(decide_notify(brief, ctx(false, Some("mine"))).show);
    }

    #[test]
    fn the_phone_suppresses_turns_it_did_not_arm() {
        // A scheduled run finishing while the phone is in your pocket must not buzz:
        // only a turn this device sent (and is waiting on) is announced.
        let scheduled = parse_push(r#"{"type":"turn","session":"heartbeat","text":"done"}"#);
        assert!(!decide_notify(scheduled.clone(), phone_ctx(false, None)).show);
        // Once this device has armed a session, that session's turn is announced...
        assert!(decide_notify(scheduled, phone_ctx(false, Some("heartbeat"))).show);
        // ...and another session's still is not.
        let other = parse_push(r#"{"type":"turn","session":"elsewhere","text":"done"}"#);
        assert!(!decide_notify(other, phone_ctx(false, Some("heartbeat"))).show);
        // The live path on the phone (the turn is its own) announces normally.
        let mine = parse_push(r#"{"type":"turn","session":"open","text":"done"}"#);
        assert!(decide_notify(mine, ctx(false, None)).show);
    }

    #[test]
    fn wording_is_shared_and_stable() {
        let turn = parse_push(r#"{"type":"turn","session":"s","text":"the answer"}"#);
        let d = decide_notify(turn, ctx(false, None));
        assert_eq!(d.summary, "Grouse replied");
        assert_eq!(d.body, "the answer");

        let brief = parse_push(r#"{"type":"notify","text":"a briefing"}"#);
        let d = decide_notify(brief, ctx(false, None));
        assert_eq!(d.summary, "Grouse briefing");
        assert_eq!(d.body, "a briefing");
    }

    #[test]
    fn the_second_path_to_the_same_turn_stays_quiet() {
        // The connection announced this turn five seconds ago; the operator's sender
        // pushes for the very same turn end. One notification, not two.
        let turn = parse_push(r#"{"type":"turn","session":"s","text":"done"}"#);
        let mut c = ctx(false, None);
        c.announced_session = Some("s".to_string());
        c.announced_secs_ago = Some(5);
        assert!(!decide_notify(turn.clone(), c).show);

        // A different session, or a stale window, is a new event.
        let mut other = ctx(false, None);
        other.announced_session = Some("elsewhere".to_string());
        other.announced_secs_ago = Some(5);
        assert!(decide_notify(turn.clone(), other).show);

        let mut stale = ctx(false, None);
        stale.announced_session = Some("s".to_string());
        stale.announced_secs_ago = Some(SAME_TURN_WINDOW_SECS + 1);
        assert!(decide_notify(turn.clone(), stale).show);

        // Briefings are never deduped against a turn: they are a different message.
        let brief = parse_push(r#"{"type":"notify","text":"brief"}"#);
        let mut c = ctx(false, None);
        c.announced_session = Some("s".to_string());
        c.announced_secs_ago = Some(1);
        assert!(decide_notify(brief, c).show);
    }

    #[test]
    fn push_envelopes_carry_the_run_id_when_the_sender_knows_it() {
        for raw in [
            r#"{"type":"turn","session":"s","runId":"r7","text":"done"}"#,
            r#"{"type":"turn","session":"s","run_id":"r7","text":"done"}"#,
            r#"{"type":"turn","session":"s","_meta":{"goose":{"activeRunId":"r7"}},"text":"done"}"#,
        ] {
            let e = parse_push(raw);
            assert_eq!(e.run_id.as_deref(), Some("r7"), "{raw}");
        }
        let e = parse_push(r#"{"type":"turn","session":"s","text":"done"}"#);
        assert_eq!(e.run_id, None);
    }

    #[test]
    fn a_second_turn_in_the_same_chat_is_not_the_same_announcement() {
        // The live connection announced run r1 a second ago; the sender now pushes
        // for the NEXT turn in the same chat. Recency alone used to swallow it.
        let second = parse_push(r#"{"type":"turn","session":"s","runId":"r2","text":"again"}"#);
        let mut c = ctx(false, None);
        c.announced_session = Some("s".to_string());
        c.announced_secs_ago = Some(1);
        assert!(decide_notify_run(second.clone(), c, Some("r1".to_string())).show);

        // The legacy entry point has no run id on the context side, so it keeps
        // the narrow same-session burst suppression and stays quiet.
        let mut c = ctx(false, None);
        c.announced_session = Some("s".to_string());
        c.announced_secs_ago = Some(1);
        assert!(!decide_notify(second, c).show);
    }

    #[test]
    fn matching_run_ids_suppress_the_other_delivery_path_across_the_window() {
        let push = parse_push(r#"{"type":"turn","session":"s","runId":"r1","text":"done"}"#);
        let mut c = ctx(false, None);
        c.announced_session = Some("s".to_string());
        c.announced_secs_ago = Some(SAME_TURN_WINDOW_SECS);
        assert!(!decide_notify_run(push.clone(), c.clone(), Some("r1".to_string())).show);

        let other_session =
            parse_push(r#"{"type":"turn","session":"other","runId":"r1","text":"done"}"#);
        assert!(decide_notify_run(other_session, c.clone(), Some("r1".to_string())).show);

        let mut stale = ctx(false, None);
        stale.announced_session = Some("s".to_string());
        stale.announced_secs_ago = Some(SAME_TURN_WINDOW_SECS + 1);
        assert!(decide_notify_run(push, stale, Some("r1".to_string())).show);
    }

    #[test]
    fn a_known_session_title_leads_the_notification() {
        let turn = parse_push(r#"{"type":"turn","session":"s","text":"the answer"}"#);
        let mut titled = ctx(false, None);
        titled.session_title = Some("Daily Digest".to_string());
        let d = decide_notify(turn.clone(), titled);
        assert_eq!(d.summary, "Daily Digest");
        assert_eq!(d.body, "the answer");

        // An empty title is not a title.
        let mut blank = ctx(false, None);
        blank.session_title = Some(String::new());
        assert_eq!(decide_notify(turn, blank).summary, "Grouse replied");
    }

    #[test]
    fn empty_payloads_are_not_notifications() {
        let e = PushEnvelope {
            kind: PushKind::Turn,
            session_id: None,
            text: String::new(),
            run_id: None,
        };
        assert!(!decide_notify(e, ctx(false, None)).show);
    }

    #[test]
    fn a_briefing_with_a_hostile_session_has_no_reply_destination() {
        // Anyone holding the UP endpoint can POST a `session`. It is not a destination
        // the sender gets to choose: the parser drops it for non-turn kinds AND the
        // decision never publishes a reply target for them.
        let brief =
            parse_push(r#"{"type":"notify","session":"roam:nas:victim","text":"brief"}"#);
        assert_eq!(brief.session_id, None);
        let d = decide_notify(brief, ctx(false, Some("mine")));
        assert!(d.show);
        assert_eq!(d.reply_session, None);

        let tasks = parse_push(r#"{"type":"task","session":"victim","text":"work"}"#);
        assert_eq!(tasks.session_id, None);
        let d = decide_notify(tasks, phone_ctx(false, None));
        assert!(d.show);
        assert_eq!(d.reply_session, None);

        // A hand-built briefing (not through parse_push) is no more replyable: the
        // decision is the choke point clients must use for every notification.
        let forged = PushEnvelope {
            kind: PushKind::Briefing,
            session_id: Some("victim".to_string()),
            text: "brief".to_string(),
            run_id: None,
        };
        let d = decide_notify(forged, ctx(false, Some("mine")));
        assert!(d.show);
        assert_eq!(d.reply_session, None);
    }

    #[test]
    fn a_turn_for_another_session_is_not_replyable() {
        let turn = parse_push(r#"{"type":"turn","session":"theirs","text":"done"}"#);
        let d = decide_notify(turn.clone(), ctx(false, Some("mine")));
        assert!(!d.show);
        assert_eq!(d.reply_session, None);

        // A single-client desktop announces even a turn it did not arm — but since
        // no client-side session matches the sender's id, it cannot offer a Reply.
        let d = decide_notify(turn, ctx(false, None));
        assert!(d.show);
        assert_eq!(d.reply_session, None);
    }

    #[test]
    fn a_roam_turn_needs_a_declared_matching_owner() {
        let turn = parse_push(r#"{"type":"turn","session":"roam:nas:s1","text":"done"}"#);
        let mut c = ctx(false, Some("roam:nas:s1"));
        assert!(!decide_notify(turn.clone(), c.clone()).show);

        c.armed_owner = Some("home".to_string());
        let d = decide_notify(turn.clone(), c.clone());
        assert!(!d.show);
        assert_eq!(d.reply_session, None);

        c.armed_owner = Some("nas".to_string());
        let d = decide_notify(turn.clone(), c.clone());
        assert!(d.show);
        assert_eq!(d.reply_session.as_deref(), Some("roam:nas:s1"));

        // The caller may pass the prefixed form too, but it is the bare label that
        // has to match — not an id the push author picked.
        c.armed_owner = Some("roam:nas".to_string());
        assert_eq!(
            decide_notify(turn, c).reply_session.as_deref(),
            Some("roam:nas:s1")
        );
    }

    #[test]
    fn a_verified_turn_is_replyable_and_the_same_run_is_not_duplicated() {
        let turn = parse_push(r#"{"type":"turn","session":"s1","runId":"r2","text":"done"}"#);
        let d = decide_notify_run(turn.clone(), ctx(false, Some("s1")), Some("r1".to_string()));
        assert!(d.show);
        assert_eq!(d.reply_session.as_deref(), Some("s1"));

        // The session this client announced from its own live path is client-side
        // evidence too; the sender cannot supply that context.
        let mut c = ctx(false, None);
        c.announced_session = Some("s1".to_string());
        assert_eq!(
            decide_notify_run(turn.clone(), c, Some("r1".to_string()))
                .reply_session
                .as_deref(),
            Some("s1")
        );

        // Same run, other delivery path: no second notification and no Reply.
        let mut c = ctx(false, Some("s1"));
        c.announced_session = Some("s1".to_string());
        c.announced_secs_ago = Some(5);
        let d = decide_notify_run(turn, c, Some("r2".to_string()));
        assert!(!d.show);
        assert_eq!(d.reply_session, None);
    }
}
