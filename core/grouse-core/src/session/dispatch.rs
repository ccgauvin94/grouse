// SPDX-License-Identifier: AGPL-3.0-or-later

//! The single `session/update` notification pipeline and its host seam.
//!
//! Both the WebSocket spine and a roam peer feed notifications into [`dispatch`];
//! [`PrefixHost`] adds a peer's id prefix without forking the dispatch rules.

use super::*;

// ---------------------------------------------------------------------------
// One notification pipeline for every transport
// ---------------------------------------------------------------------------

/// What a connection asks the core to do with a `session/update`. The spine
/// and a roam peer both hand their notifications to [`dispatch`] with an
/// implementation of this; the transport is only `display_id` + the wire.
/// Identity of one deferred Full-refresh cache invalidation. All fields are
/// checked together before a marker is consumed or a cache is deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CacheInvalidationClaim {
    pub token: u64,
    pub open_token: Option<u64>,
    pub generation: u64,
    pub endpoint: Option<String>,
}

pub(crate) trait DispatchHost: Send + Sync {
    /// Display id for a wire session id (identity, or the peer prefix).
    fn display_id(&self, wire: &str) -> String;
    /// Whether this display session's owning endpoint verified Goose enrichment.
    /// Test hosts retain the legacy Goose behavior explicitly; production Core
    /// resolves the owner for every key.
    fn supports_goose(&self, _key: &str) -> bool {
        false
    }
    /// The store for a display id.
    fn store(&self, key: &str) -> Arc<crate::transcript::TranscriptStore>;
    /// Session metadata (`session_info_update`).
    fn touched(&self, key: String, title: String, updated_at: String);
    /// Run start (non-empty id) or end (empty id).
    fn active_run(&self, key: String, run_id: String);
    /// The wire carrying `key`'s turn is gone, so nothing on it can ever end
    /// that turn. Ending it is the transport's call, not a timeout's: only the
    /// connection knows the reply it was waiting for can no longer arrive.
    fn turn_lost(&self, key: &str);
    /// A config snapshot (only while `key` is displayed).
    fn config(&self, key: &str, options: Vec<ConfigOption>, full: bool);
    fn usage(&self, key: &str, used: i64, size: i64, cost: f64, currency: String);
    fn commands(&self, key: &str, commands: Vec<crate::SlashCommand>);
    /// A permission prompt, including one for a background session.
    fn permission(&self, key: &str, request: PermissionRequest);
    /// Claim the open/verification window before painting or awaiting a probe.
    /// The token is released only by the matching owner.
    fn begin_open(&self, _key: &str) -> Option<u64> {
        // Non-Core test hosts retain the legacy behavior. Production Core
        // overrides this with its token-scoped admission map.
        Some(1)
    }
    fn end_open(&self, _key: &str, _token: u64) {}
    /// A `session/load` replay is beginning for `key`. `suppress` marks a load
    /// whose rows must be DISCARDED: the cache it was planned from is current,
    /// so the minimal tail the server replays is already on screen and letting
    /// it land would append a second copy of the last turn (measured on the
    /// peer, which had no such gate: +64 rows on every fresh-cache open).
    fn begin_replay(&self, key: &str, suppress: bool);
    /// Close content admission during rollback without starting a new replay or
    /// changing its progress counters.
    fn hold_replay_admission(&self, _key: &str) {}
    /// Release the rollback admission hold after the old snapshot and replay
    /// state have been restored. This is separate from `end_replay`: ending the
    /// replay must not reopen the wire while rollback is still in progress.
    fn release_replay_admission(&self, _key: &str) {}
    /// The replay about to begin for `key` runs BEHIND rows already on screen (a
    /// merge catch-up): it must report no progress. A loading bar belongs to an
    /// open that has nothing to show yet, not to one that is quietly checking
    /// for new messages. Call it before [`DispatchHost::begin_replay`]; it lasts
    /// until [`DispatchHost::end_replay`]. Default: no progress to silence.
    fn quiet_replay(&self, _key: &str) {}
    /// A live turn started for `key` (a replay is over).
    fn end_replay(&self, key: &str);
    /// Restart progress for one replay attempt without releasing the session's
    /// replay gate. Used when a bounded response needs a full-load retry.
    fn restart_replay(&self, _key: &str, _suppress: bool) {}
    /// Run queued work only after replay rollback/hold cleanup has finished.
    fn replay_cleanup(&self, _key: &str) {}
    fn replaying(&self, key: &str) -> bool;

    /// One message id ingested by a `session/load` replay, for the reload
    /// progress the clients paint.
    fn replay_tick(&self, key: &str, message_id: &str);
    /// Number of distinct messages ingested by the current replay. Suppressed
    /// and quiet replays still count rows; progress rendering does not.
    fn replay_row_count(&self, _key: &str) -> Option<usize> {
        // Unknown for non-Core test hosts. Production Core overrides this with
        // the actual distinct-message count; unknown must not look empty.
        None
    }
    /// Mark a session as not safe to stamp as settled. Used when a successful
    /// reply contains no replay rows and the old paint must remain retryable.
    fn mark_incomplete(&self, _key: &str) {}
    /// A backfill page is being ingested for `key`. Its rows land in a SCRATCH
    /// store, so anything that belongs to the live turn — step labels, the green
    /// dot, usage, commands, config — must not fire for them (they are history,
    /// not news).
    fn paging(&self, key: &str) -> bool;
    /// The `session/load` reply reported a backlog of `skipped` leading messages
    /// (`0` = the transcript is complete), and `tail` is how much trailing
    /// history that load asked for. Drives `has_older` at the store's origin and
    /// sizes the next page.
    fn replay_backlog(&self, key: &str, skipped: usize, tail: usize);
    /// Fresh-cache opens drop replayed rows; other transports keep them.
    fn accepts_chat(&self, key: &str) -> bool;
    /// Accept a content chunk only when it belongs to the current replay (or
    /// to ordinary live traffic when no replay/page owns the session). The
    /// message id lets a live chunk arriving beside a replay be rejected without
    /// dropping the replay's own rows. `live_content` is true only for actual
    /// transcript/tool updates, never for metadata such as session info; only
    /// the former may end a remote-run follower.
    fn accepts_chat_message(
        &self,
        key: &str,
        _message_id: Option<&str>,
        _live_content: bool,
    ) -> bool {
        self.accepts_chat(key)
    }
    /// Background content arrived (green dot).
    fn background(&self, key: &str);
    /// A connection reached ready; queued intents may flush.
    fn endpoint_ready(&self, label: Option<&str>);
    /// Stable identity of the Core that owns this dispatch host. Zero means an
    /// unowned/test host and is treated as a wildcard by listener registries.
    fn owner_id(&self) -> usize {
        0
    }
    /// A session's working directory changed on this connection's owning Core.
    /// The default keeps test hosts and non-Core transports inert.
    fn working_dir_updated(&self, _session_id: &str, _cwd: &str) {}
    /// One line in the user-visible turn log (CONTRACT §7). The shared load
    /// lifecycle records its paint verdict and any merge gap here, so "it reloaded
    /// from scratch" can be told apart from "it waited on a probe" from the app,
    /// without a debugger. Default: nowhere to put it (test hosts).
    fn note(&self, _line: String) {}
    /// Persist a session's store with the core's freshness/incomplete rule.
    fn cache_session(&self, key: &str);
    /// Apply or abandon deferred full-refresh cache invalidation. `success`
    /// is true only after an authoritative replay; failure preserves rollback.
    /// Legacy transport teardown uses this unscoped form; replay uses the
    /// claim-scoped form below so an old connection cannot consume a new claim.
    fn cache_invalidation(&self, _key: &str, _success: bool) {}
    /// Apply or abandon invalidation only when `claim` still owns the marker.
    fn cache_invalidation_claim(&self, key: &str, success: bool, _claim: CacheInvalidationClaim) {
        self.cache_invalidation(key, success);
    }
    /// Arm deferred invalidation for a forced refresh that is about to start.
    fn arm_cache_invalidation(&self, _key: &str) -> CacheInvalidationClaim {
        CacheInvalidationClaim::default()
    }
    /// Record a session's [`crate::session::freshness_token`] (the cache-freshness
    /// baseline) without emitting a touch event.
    fn record_freshness(&self, key: &str, token: &str);
    /// The baseline [`DispatchHost::record_freshness`] last recorded for `key` —
    /// the exact value a cache is stamped WITH (`Core::save_cache_for`), so this
    /// is the only thing a paint plan may compare it against.
    ///
    /// A transport that keeps its own copy of the field (the roam peer kept its
    /// session list) drifts from it the moment anything updates one and not the
    /// other: the two disagree forever, `plan_paint` never reports fresh, and
    /// every single open replays [`REPLAY_TAIL`] messages — a chat that looks
    /// like it is re-downloaded on each switch. Empty means "unknown"; callers
    /// fall back to their own copy.
    fn freshness(&self, key: &str) -> String;
    /// The config options last reported for `key` (the chat's own provider /
    /// model / effort). A live-turn open binds without a `session/load`, so it
    /// re-emits these instead of leaving another chat's picker on screen.
    /// Default: nothing known (test hosts).
    fn session_config(&self, _key: &str) -> Vec<ConfigOption> {
        Vec::new()
    }
    /// Whether `key`'s store is known to be truncated (a turn in flight, or one
    /// that ended in error), so a plan may not treat it as current or use it as
    /// a merge base. The peer used to pass a hard-coded `false` here.
    fn is_incomplete(&self, key: &str) -> bool;
    /// Whether a TURN is live for `key` right now — the one state in which the
    /// store is newer than the server (messages are persisted on completion, so
    /// the reply being streamed is not in any replay). Distinct from
    /// `is_incomplete`, which also covers a turn that ended badly.
    fn turn_in_flight(&self, key: &str) -> bool;
    /// Clear `key`'s incomplete flag: a load answered against the server, so the
    /// store is settled up to that answer.
    fn clear_incomplete(&self, key: &str);
    /// The mode a session was listed or created with (`chat` / `dev`).
    ///
    /// A tag is write-only, so a mode is learned either at creation or from the
    /// per-value walk, and both are long before the turn it decides: the advisor runs
    /// at TURN END, so the core has to remember what the list taught it. Default:
    /// ignore, which is what a transport with nothing to say should do.
    fn session_mode(&self, _key: &str, _mode: &str) {}
    /// A plain tool call landed in `run_id` — the end-of-turn summarizer's
    /// worklist for `key`, oldest first.
    fn tool_run(&self, key: &str, run_id: &str);
    /// A call opened a NEW step, so every earlier step of this turn is now
    /// closed and can be labelled while the turn is still running. Without this
    /// a chip shows the provisional label (the thinking's first line) until the
    /// whole turn ends, which is most of what a reader sees.
    fn step_closed(&self, key: &str);
    /// Re-read `key`'s stamp from its server. `persist` writes the store with
    /// it — only after a FULL replay (the content is current) or our own turn.
    fn stamp_probe(&self, key: &str, persist: bool);
    /// True while `key` is the hidden summarizer session (its chunks are core
    /// bookkeeping, never chat content).
    fn is_summarizer(&self, key: &str) -> bool;
    /// Consume a summarizer agent chunk; true when `key` is a summarizer.
    fn summarizer_chunk(&self, key: &str, text: &str) -> bool;
    /// Take the summarizer's reply text (the id stays registered until the
    /// truncate completes).
    fn take_summarizer_reply(&self, key: &str) -> String;
}

/// Prefix a peer's session ids on top of the core's host.
///
/// The core owns its peers (`Core` → `RoamPeer`), so this holds a WEAK host
/// reference: a strong one would make Core → peer → host → Core a cycle and
/// leak the core.
pub(crate) struct PrefixHost {
    label: String,
    inner: std::sync::Weak<dyn DispatchHost>,
    /// The stores outlive the core's Arc in a background peer task; keeping
    /// them directly avoids a panic after the core drops.
    hub: Arc<SessionHub>,
}

impl PrefixHost {
    pub(crate) fn new(label: String, inner: Arc<dyn DispatchHost>, hub: Arc<SessionHub>) -> Self {
        Self {
            label,
            inner: Arc::downgrade(&inner),
            hub,
        }
    }

    fn host(&self) -> Option<Arc<dyn DispatchHost>> {
        self.inner.upgrade()
    }
}

/// The peer's host: the core's, with this label's prefix on display ids.
///
/// **Every trait method is required, and this wrapper forwards ALL of them — that
/// is the ratchet.** A method carrying a default body can be skipped here without
/// a word from the compiler, and the peer then behaves differently from the main
/// wire in a way nothing can see: `listed_stamp`/`is_incomplete` were defaulted,
/// so roam kept comparing a cached transcript against its own session list and
/// replayed a tail on every open (2026-11-06, two rounds to find because both my
/// tests and the compiler were looking past the wrapper). Adding a method to the
/// trait now breaks this impl until someone decides how to forward it.
impl DispatchHost for PrefixHost {
    fn display_id(&self, wire: &str) -> String {
        display_id(Some(&self.label), wire)
    }
    fn supports_goose(&self, key: &str) -> bool {
        self.host().is_some_and(|host| host.supports_goose(key))
    }
    fn store(&self, key: &str) -> Arc<crate::transcript::TranscriptStore> {
        // The dispatch funnel: a backfill page's rows go to its scratch store
        // (see `SessionHub::dispatch_store`).
        self.hub.dispatch_store(key)
    }
    fn touched(&self, key: String, title: String, updated_at: String) {
        if let Some(host) = self.host() {
            host.touched(key, title, updated_at);
        }
    }
    fn active_run(&self, key: String, run_id: String) {
        if let Some(host) = self.host() {
            host.active_run(key, run_id);
        }
    }
    fn turn_lost(&self, key: &str) {
        if let Some(host) = self.host() {
            host.turn_lost(key);
        }
    }
    fn config(&self, key: &str, options: Vec<ConfigOption>, full: bool) {
        if let Some(host) = self.host() {
            host.config(key, options, full);
        }
    }
    fn usage(&self, key: &str, used: i64, size: i64, cost: f64, currency: String) {
        if let Some(host) = self.host() {
            host.usage(key, used, size, cost, currency);
        }
    }
    fn commands(&self, key: &str, commands: Vec<crate::SlashCommand>) {
        if let Some(host) = self.host() {
            host.commands(key, commands);
        }
    }
    fn permission(&self, key: &str, request: PermissionRequest) {
        if let Some(host) = self.host() {
            host.permission(key, request);
        }
    }
    fn begin_open(&self, key: &str) -> Option<u64> {
        self.host().and_then(|host| host.begin_open(key))
    }
    fn end_open(&self, key: &str, token: u64) {
        if let Some(host) = self.host() {
            host.end_open(key, token);
        }
    }
    fn begin_replay(&self, key: &str, suppress: bool) {
        if let Some(host) = self.host() {
            host.begin_replay(key, suppress);
        }
    }
    fn hold_replay_admission(&self, key: &str) {
        if let Some(host) = self.host() {
            host.hold_replay_admission(key);
        }
    }
    fn release_replay_admission(&self, key: &str) {
        if let Some(host) = self.host() {
            host.release_replay_admission(key);
        }
    }
    fn quiet_replay(&self, key: &str) {
        if let Some(host) = self.host() {
            host.quiet_replay(key);
        }
    }
    fn replay_tick(&self, key: &str, message_id: &str) {
        if let Some(host) = self.host() {
            host.replay_tick(key, message_id);
        }
    }
    fn replay_row_count(&self, key: &str) -> Option<usize> {
        self.host().and_then(|host| host.replay_row_count(key))
    }
    fn mark_incomplete(&self, key: &str) {
        if let Some(host) = self.host() {
            host.mark_incomplete(key);
        }
    }
    fn end_replay(&self, key: &str) {
        if let Some(host) = self.host() {
            host.end_replay(key);
        }
    }
    fn restart_replay(&self, key: &str, suppress: bool) {
        if let Some(host) = self.host() {
            host.restart_replay(key, suppress);
        }
    }
    fn replay_cleanup(&self, key: &str) {
        if let Some(host) = self.host() {
            host.replay_cleanup(key);
        }
    }
    fn replaying(&self, key: &str) -> bool {
        self.host().is_some_and(|host| host.replaying(key))
    }
    fn paging(&self, key: &str) -> bool {
        self.host().is_some_and(|host| host.paging(key))
    }
    fn replay_backlog(&self, key: &str, skipped: usize, tail: usize) {
        if let Some(host) = self.host() {
            host.replay_backlog(key, skipped, tail);
        }
    }
    fn accepts_chat(&self, key: &str) -> bool {
        // The suppression window is the CORE's (one decision for both wires):
        // hardcoding `true` here kept a fresh-cache open from discarding its
        // replayed tail, so every such open appended the last turn again.
        match self.host() {
            Some(host) => host.accepts_chat(key),
            None => true,
        }
    }
    fn accepts_chat_message(
        &self,
        key: &str,
        message_id: Option<&str>,
        live_content: bool,
    ) -> bool {
        match self.host() {
            Some(host) => host.accepts_chat_message(key, message_id, live_content),
            None => true,
        }
    }
    fn background(&self, key: &str) {
        if let Some(host) = self.host() {
            host.background(key);
        }
    }
    fn endpoint_ready(&self, _label: Option<&str>) {
        if let Some(host) = self.host() {
            host.endpoint_ready(Some(&self.label));
        }
    }
    fn owner_id(&self) -> usize {
        self.host().map(|host| host.owner_id()).unwrap_or(0)
    }
    fn working_dir_updated(&self, session_id: &str, cwd: &str) {
        if let Some(host) = self.host() {
            host.working_dir_updated(session_id, cwd);
        }
    }
    /// FORWARDED like the stamp accessors above: the trait's default is a no-op,
    /// so without this every paint verdict and merge gap on a PEER would be
    /// invisible in the turn log — the one transport where an open is slow enough
    /// to need the record.
    fn note(&self, line: String) {
        if let Some(host) = self.host() {
            host.note(line);
        }
    }
    fn cache_session(&self, key: &str) {
        if let Some(host) = self.host() {
            host.cache_session(key);
        }
    }
    fn cache_invalidation(&self, key: &str, success: bool) {
        if let Some(host) = self.host() {
            host.cache_invalidation(key, success);
        }
    }
    fn cache_invalidation_claim(&self, key: &str, success: bool, claim: CacheInvalidationClaim) {
        if let Some(host) = self.host() {
            host.cache_invalidation_claim(key, success, claim);
        }
    }
    fn arm_cache_invalidation(&self, key: &str) -> CacheInvalidationClaim {
        self.host()
            .map(|host| host.arm_cache_invalidation(key))
            .unwrap_or_default()
    }
    fn record_freshness(&self, key: &str, updated_at: &str) {
        if let Some(host) = self.host() {
            host.record_freshness(key, updated_at);
        }
    }
    fn session_mode(&self, key: &str, mode: &str) {
        // The trait's default is a no-op, so forgetting this forward silently
        // stranded every roam DEV session's mode at the core: the advisor runs
        // at turn end, long after the list that taught us the mode.
        if let Some(host) = self.host() {
            host.session_mode(key, mode);
        }
    }
    /// FORWARDED, not defaulted. The trait's defaults are the empty stamp and
    /// `false`, which is exactly the wrong answer here: a peer's paint plan would
    /// then compare the cache against the peer's own session list again (the
    /// drift that made every roam open replay a tail) and treat an incomplete
    /// store as settled. A `DispatchHost` wrapper that forgets these two is
    /// invisible to the compiler, so the regression test lives next to the peer.
    fn freshness(&self, key: &str) -> String {
        self.host().map(|host| host.freshness(key)).unwrap_or_default()
    }
    fn session_config(&self, key: &str) -> Vec<ConfigOption> {
        // FORWARDED so a live-turn reopen on a peer re-emits the PEER chat's
        // own config, exactly like the main wire's cached options.
        self.host()
            .map(|host| host.session_config(key))
            .unwrap_or_default()
    }
    fn is_incomplete(&self, key: &str) -> bool {
        self.host().is_some_and(|host| host.is_incomplete(key))
    }
    fn turn_in_flight(&self, key: &str) -> bool {
        self.host().map(|host| host.turn_in_flight(key)).unwrap_or(false)
    }
    fn clear_incomplete(&self, key: &str) {
        if let Some(host) = self.host() {
            host.clear_incomplete(key);
        }
    }
    fn tool_run(&self, key: &str, run_id: &str) {
        if let Some(host) = self.host() {
            host.tool_run(key, run_id);
        }
    }
    fn step_closed(&self, key: &str) {
        if let Some(host) = self.host() {
            host.step_closed(key);
        }
    }
    fn stamp_probe(&self, key: &str, persist: bool) {
        if let Some(host) = self.host() {
            host.stamp_probe(key, persist);
        }
    }
    fn is_summarizer(&self, key: &str) -> bool {
        self.host().is_some_and(|host| host.is_summarizer(key))
    }
    fn summarizer_chunk(&self, key: &str, text: &str) -> bool {
        self.host().is_some_and(|host| host.summarizer_chunk(key, text))
    }
    fn take_summarizer_reply(&self, key: &str) -> String {
        self.host()
            .map(|host| host.take_summarizer_reply(key))
            .unwrap_or_default()
    }
}

/// What a `session_info_update` declares about its session's run, in goose's
/// three states:
///
/// * `Some(id)` — a run is live; its id is the steer key.
/// * `Some("")` — goose EXPLICITLY says no run is live (`activeRunId: null`).
///   This is the client's earliest authoritative end-of-turn, emitted before
///   goose answers `session/prompt`.
/// * `None` — the update says nothing about runs. The generated session-name
///   update carries only `title`/`messageCount` with no `goose` key and can
///   land mid-turn, so it must never be read as an end.
#[cfg(test)]
pub(crate) fn declared_run_state(
    info: &agent_client_protocol::schema::v1::SessionInfoUpdate,
) -> Option<String> {
    declared_run_state_for_endpoint(info, true)
}

pub(crate) fn declared_run_state_for_endpoint(
    info: &agent_client_protocol::schema::v1::SessionInfoUpdate,
    goose: bool,
) -> Option<String> {
    if !goose {
        return None;
    }
    info.meta
        .as_ref()
        .and_then(|meta| meta.get("goose"))
        .and_then(|goose| goose.get("activeRunId"))
        .map(|value| value.as_str().unwrap_or_default().to_string())
}

/// The run a raw `session/info` reply's `session` object declares, in the same three
/// states as [`declared_run_state`]: `Some(id)` live, `Some("")` explicitly idle, and
/// `None` when the reply says nothing about runs.
///
/// Same key path goose uses on the notification (`_meta.goose.activeRunId`); the two
/// differ only in shape, which is why this is a six-line adapter rather than a second
/// policy. A caller must apply the same rule as the notification path: a probe may seed
/// a run it finds, never settle one (its snapshot can predate the notification).
pub(crate) fn declared_run_in_info(session: &serde_json::Value) -> Option<String> {
    declared_run_in_info_for_endpoint(session, true)
}

pub(crate) fn declared_run_in_info_for_endpoint(
    session: &serde_json::Value,
    goose: bool,
) -> Option<String> {
    if !goose {
        return None;
    }
    session
        .pointer("/_meta/goose/activeRunId")
        .map(|value| value.as_str().unwrap_or_default().to_string())
}

/// The single `session/update` dispatch. Every transport calls this; there is
/// no second copy of the accumulation rules.
pub(crate) fn dispatch(
    host: &dyn DispatchHost,
    notif: agent_client_protocol::schema::v1::SessionNotification,
) {
    use agent_client_protocol::schema::v1::SessionUpdate;

    let wire = notif.session_id.to_string();
    let key = host.display_id(&wire);
    let goose = host.supports_goose(&key);
    // The hidden summarizer session is the core's own bookkeeping: collect its
    // text and keep every one of its updates out of the chat stores.
    if let agent_client_protocol::schema::v1::SessionUpdate::AgentMessageChunk(chunk) =
        &notif.update
    {
        if host.summarizer_chunk(&key, &chunk_text(chunk)) {
            return;
        }
    } else if host.is_summarizer(&key) {
        return;
    }
    // A replay's progress counts MESSAGES, not chunks — a message arrives as
    // many — so the number is comparable with the server's `messageCount`.
    let message_id = match &notif.update {
        SessionUpdate::UserMessageChunk(c) => c.message_id.as_ref().map(|m| m.to_string()),
        SessionUpdate::AgentMessageChunk(c) => c.message_id.as_ref().map(|m| m.to_string()),
        SessionUpdate::AgentThoughtChunk(c) => c.message_id.as_ref().map(|m| m.to_string()),
        _ => None,
    };
    // Session-info, usage, config and command updates also pass through this
    // admission function, but they are not evidence that a remote run's stream
    // reached us. Only transcript/tool updates may retire that follower.
    let live_content = matches!(
        &notif.update,
        SessionUpdate::UserMessageChunk(_)
            | SessionUpdate::AgentMessageChunk(_)
            | SessionUpdate::AgentThoughtChunk(_)
            | SessionUpdate::ToolCall(_)
            | SessionUpdate::ToolCallUpdate(_)
    );
    let accepts = host.accepts_chat_message(&key, message_id.as_deref(), live_content);
    if host.replaying(&key) && accepts {
        if let Some(mid) = message_id.as_deref() {
            host.replay_tick(&key, mid);
        }
    }
    let store = host.store(&key);
    // A backfill page is HISTORY: its rows land in a scratch store and must not
    // drive the live turn's machinery (labels, green dot, usage, commands).
    let paging = host.paging(&key);
    let mut content = false;
    match notif.update {
        SessionUpdate::UserMessageChunk(chunk) => {
            if accepts {
                if let Some(uri) = content_image_uri(&chunk.content) {
                    store.append_image(
                        "user",
                        &uri,
                        chunk
                            .message_id
                            .as_ref()
                            .map(|id| id.to_string())
                            .as_deref(),
                    );
                } else {
                    let text = chunk_text(&chunk);
                    if !text.is_empty() {
                        let created = chunk_created_for_endpoint(&chunk, goose);
                        let mid = chunk.message_id.map(|id| id.to_string());
                        store.append_chunk_at("user", &text, mid.as_deref(), false, created);
                    }
                }
                content = true;
            }
        }
        SessionUpdate::AgentMessageChunk(chunk) => {
            if accepts {
                if let Some(uri) = content_image_uri(&chunk.content) {
                    store.append_image(
                        "agent",
                        &uri,
                        chunk
                            .message_id
                            .as_ref()
                            .map(|id| id.to_string())
                            .as_deref(),
                    );
                } else {
                    let text = chunk_text(&chunk);
                    if !text.is_empty() {
                        let created = chunk_created_for_endpoint(&chunk, goose);
                        let mid = chunk.message_id.map(|id| id.to_string());
                        store.append_chunk_at("agent", &text, mid.as_deref(), false, created);
                    }
                }
                content = true;
            }
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            if accepts {
                let text = chunk_text(&chunk);
                if !text.is_empty() {
                    if host.replaying(&key) {
                        // A replayed thought is framing for the tool run it
                        // precedes, never a row of its own.
                        store.replay_thought(&text);
                    } else {
                        store.append_chunk("thought", &text, None, true);
                        content = true;
                    }
                }
            }
        }
        SessionUpdate::ToolCall(tool) => {
            if accepts {
                let id = tool.tool_call_id.to_string();
                // A SHARE is not a step in a loop: it becomes its own card, and the
                // rest of the tool machinery (runs, summaries, the chip group) is
                // skipped for it. Recognising it from the CALL (meta + arguments)
                // is what keeps the card out of the model's prose.
                if let Some(file) = share_from_tool_call_for_endpoint(&tool, goose) {
                    store.shared_file(&file, &id);
                    // A share is still CONTENT: the background green dot must be
                    // set for a chat that produced a file. The early `return`
                    // here used to skip the `host.background` below entirely.
                    content = true;
                } else {
                    let (kind, detail) = tool_call_kind_for_endpoint(&tool, goose);
                    // Keep the tool NAME BEFORE the row: the title is the model's prose,
                    // and both the activity panel and the transcript's grouping rule need
                    // to know a call is a delegate (background work) rather than a step of
                    // this turn (gh#60).
                    store.tool_name(&id, &tool_call_name_for_endpoint(&tool, goose));
                    store.tool_call(&tool.title, &detail, &id, kind);
                    // The end-of-turn summarizer labels the turn's plain runs.
                    if let Some(run_id) = store.run_id_for(&id).filter(|_| !paging) {
                        // The call anchors its own run ⇒ it OPENED a step, so the one
                        // above it is finished and can be labelled now rather than at
                        // the end of the turn.
                        let opened_step = run_id == id;
                        host.tool_run(&key, &run_id);
                        if opened_step {
                            host.step_closed(&key);
                        }
                    }
                    content = true;
                }
            }
        }
        SessionUpdate::ToolCallUpdate(update) => {
            if accepts {
                apply_tool_update_for_endpoint(&store, &update, goose);
                content = true;
            }
        }
        SessionUpdate::UsageUpdate(usage) => {
            let (amount, currency) = usage
                .cost
                .as_ref()
                .map(|cost| (cost.amount, cost.currency.clone()))
                .unwrap_or((0.0, String::new()));
            if !paging {
                host.usage(&key, usage.used as i64, usage.size as i64, amount, currency);
            }
        }
        SessionUpdate::SessionInfoUpdate(info) => {
            // `activeRunId` is three-state, and the difference between the last
            // two states is load-bearing:
            //
            //   "run_x"  — a run started (steer becomes available).
            //   null     — goose SAYS the run is over. This is the earliest
            //              authoritative end-of-turn the client ever gets: goose
            //              emits it before it answers `session/prompt`, so a lost
            //              or late response no longer strands the turn.
            //   absent   — says nothing about runs at all. The generated
            //              session-name update carries only `title`/`messageCount`
            //              with no `goose` key, and it can land mid-turn; reading
            //              it as "no run" used to clear the steer affordance in
            //              the middle of a live run.
            if let Some(run_id) = declared_run_state_for_endpoint(&info, goose) {
                host.active_run(key.clone(), run_id.clone());
                // A live run id can arrive WHILE a load is replaying (the server
                // pushes touches for other clients' writes too). Ending the
                // replay here also clears the suppression window, so the rest
                // of the replay paints on top of the cache. The replay's own
                // guard owns `end_replay` and closes it at the right time.
                if !run_id.is_empty() && !host.replaying(&key) {
                    host.end_replay(&key);
                }
            }
            let title = info
                .title
                .value()
                .map(|t| t.to_string())
                .unwrap_or_default();
            let updated_at = info
                .updated_at
                .value()
                .map(|t| t.to_string())
                .unwrap_or_default();
            if !title.is_empty() || !updated_at.is_empty() {
                host.touched(key.clone(), title, updated_at);
            }
        }
        SessionUpdate::ConfigOptionUpdate(config) if !paging => {
            let options = config
                .config_options
                .iter()
                .map(|option| ConfigOption {
                    id: option.id.to_string(),
                    value: config_option_value(option),
                    name: option.name.clone(),
                    choices: Vec::new(),
                })
                .collect();
            host.config(&key, options, false);
        }
        SessionUpdate::AvailableCommandsUpdate(commands) => {
            // The full record, not just the name: recipe slash commands (and
            // goose's built-ins) are otherwise indistinguishable in the
            // composer's autocomplete, and `hint` says whether one takes text.
            let commands: Vec<crate::SlashCommand> = commands
                .available_commands
                .iter()
                .map(|command| crate::SlashCommand {
                    name: command.name.clone(),
                    description: command.description.clone(),
                    hint: match &command.input {
                        Some(agent_client_protocol::schema::v1::AvailableCommandInput::Unstructured(
                            input,
                        )) => input.hint.clone(),
                        _ => String::new(),
                    },
                })
                .collect();
            if !paging {
                host.commands(&key, commands);
            }
        }
        _ => {}
    }
    if content && !paging {
        host.background(&key);
    }
}

/// Apply a tool lifecycle update: app promotion, live output, final content.
pub(crate) fn apply_tool_update_for_endpoint(
    store: &crate::transcript::TranscriptStore,
    update: &agent_client_protocol::schema::v1::ToolCallUpdate,
    goose: bool,
) {
    let id = update.tool_call_id.to_string();
    let status = update
        .fields
        .status
        .as_ref()
        .map(tool_call_status_str)
        .unwrap_or_default();
    if let Some(step) = tool_subagent_step_for_endpoint(update, goose) {
        store.tool_step(&id, step);
    }
    if let Some((uri, ext)) = tool_call_app_for_endpoint(update, goose) {
        if status != "in_progress" {
            store.tool_app(&id, &uri, &ext);
        }
    }
    if let Some(chunk) = tool_live_output_for_endpoint(update, goose) {
        if !chunk.is_empty() {
            store.tool_update(&id, status, &chunk, true);
        }
        return;
    }
    let output = tool_final_output(update);
    store.tool_update(&id, status, &output, false);
}

