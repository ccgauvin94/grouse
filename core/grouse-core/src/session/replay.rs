// SPDX-License-Identifier: AGPL-3.0-or-later

//! `session/load` paint policy and replay lifecycle, shared by both transports.
//!
//! The paint decision, its verification against the server, and the held replay
//! that lands one window live in this module; transports only supply an
//! [`super::ChatEndpoint`] and a [`super::DispatchHost`].

use super::*;

/// Trailing messages requested from `session/load` for a stale-but-settled
/// cache. Counted in server-side messages (tool requests/responses included);
/// the server widens to the nearest turn boundary. Large enough that the
/// replayed window always overlaps the cached tail it merges against.
pub(crate) const REPLAY_TAIL: usize = 100;

/// Trailing messages a FIRST load asks for when there is no cache to paint
/// (docs/TRANSCRIPT_MODEL.md, "Windows": recent first, older on demand).
///
/// This used to be unbounded — no `_meta.replayTail` at all — so opening a chat
/// this device had not seen streamed its entire history, held it silently, and
/// painted 60 rows at the end (grouse#18's single windowed paint). Measured on
/// the Assistant thread: 4,221 messages before the first row appeared. Bounded,
/// the newest turn paints in one round trip and the rest arrives while the user
/// reads it, a page at a time, when it is asked for.
pub(crate) const OPEN_TAIL: usize = 80;

/// The tail a load owes for a paint mode. `0` means the whole session (a full
/// rebuild that must see everything, e.g. a resync after a remote change).
pub(crate) fn first_tail(suppress: bool, merge: bool) -> usize {
    if suppress {
        1
    } else if merge {
        REPLAY_TAIL
    } else {
        OPEN_TAIL
    }
}

/// What one `session/load` owes: the two paint gates and the size of the window
/// it asks the wire for. Grouped because they are read as one decision — a
/// caller that sets `suppress` but a full `tail` (or the reverse) is a bug, and
/// a value makes that visible at one site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReplayAsk {
    /// The cache is current and authoritative: discard the replayed rows.
    pub suppress: bool,
    /// The cache is the merge BASE for the replayed tail.
    pub merge: bool,
    /// Trailing messages to request (`0` = the whole session).
    pub tail: usize,
}

impl ReplayAsk {
    /// The ask implied by a paint mode: a fresh cache needs one message (only to
    /// bind the session), a stale one needs the overlapping tail, and nothing to
    /// paint owes the last [`OPEN_TAIL`] messages.
    pub(crate) fn for_mode(suppress: bool, merge: bool) -> Self {
        Self {
            suppress,
            merge,
            tail: first_tail(suppress, merge),
        }
    }

    /// The ask for a session whose STORE is already the newest copy: bind the
    /// session on the wire with the smallest legal replay and discard it. One
    /// message is enough to bind — the server widens it to the last turn, and a
    /// suppression drops every row of it.
    pub(crate) fn bind_only() -> Self {
        Self {
            suppress: true,
            merge: false,
            tail: 1,
        }
    }
}

/// The cache-freshness token for a session the server reports `message_count`
/// messages for — the ONLY value a cached transcript's stamp is compared with.
///
/// It is a message count, not `updatedAt`, because the server has two
/// `updatedAt`s and they never agree (measured 2026-12-09 against goose.gauvin.id):
/// `session/list` reports the last-activity time (`…Z`), which an open does not
/// move, while `_goose/unstable/session/info` reports the row's write time
/// (`…+00:00`), which EVERY `session/load` moves — so a cache stamped from one and
/// compared with the other was stale on every open, and every open, even a switch
/// back to a chat left seconds earlier, merged a tail and repainted the chat. The
/// count is the same in both replies and moves only when a message is persisted.
/// Empty (unknown) for a negative count, so an unknown never matches.
pub(crate) fn freshness_token(message_count: i64) -> String {
    if message_count < 0 {
        String::new()
    } else {
        format!("messages:{message_count}")
    }
}

/// Freshness for one session summary. Goose's message count remains the
/// authoritative token. A plain ACP server has no Goose count metadata, so its
/// standard last-activity timestamp is the fallback; unlike Goose's write-time
/// probe timestamp, a compliant plain `session/list` does not move it on load.
pub(crate) fn freshness_token_for_session(
    message_count: i64,
    updated_at: &str,
    goose: bool,
) -> String {
    if goose {
        freshness_token(message_count)
    } else if updated_at.is_empty() {
        String::new()
    } else {
        // A plain server's `_meta.messageCount` is not a Goose freshness
        // contract. Only the standard last-activity timestamp is portable.
        updated_at.to_string()
    }
}

/// Confirm a "the cache is current, throw the replay away" decision against the
/// server before honouring it, and turn it into a bounded merge when it is wrong.
///
/// A suppression is the ONE load that discards what the wire sends, so it can
/// never learn it was wrong. `plan_paint` decides it from the cache's stamp and
/// the baseline the core last saw in `session/list` (or a `session_info_update`)
/// — and that baseline does not move when ANOTHER client writes to the session:
/// nothing obliges the server to notify us, and a roam peer only re-lists on a
/// reconnect or an explicit relist. So the everyday "refresh" (`RefreshMode::
/// Quick`) compared a saved stamp with a stale copy of the same stamp, called
/// the cache fresh, dropped the replay, and fetched nothing — a refresh that
/// silently does nothing, worst on a chat another client (Desktop, the CLI, a
/// scheduled run, the assistant's thread append) is actively writing to.
///
/// One `session/info` probe settles it. Cheap, and only on the suppress path:
/// a cache that already knows it is stale takes the merge directly.
async fn probe_freshness(endpoint: &dyn ChatEndpoint, key: &str) -> Option<String> {
    let params = json!({ "sessionId": endpoint.wire_id(key) });
    request(endpoint, "_goose/unstable/session/info", params)
        .await
        .ok()
        .and_then(|reply| reply.pointer("/session/_meta/messageCount").and_then(Value::as_i64))
        .map(freshness_token)
        .filter(|token| !token.is_empty())
}

pub(crate) async fn verified_ask(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    key: &str,
    ask: ReplayAsk,
) -> ReplayAsk {
    // A plain ACP endpoint has neither `_goose/unstable/session/info` nor the
    // replay metadata needed for a safe tail merge. A fresh-cache suppression
    // therefore cannot be verified: rebuild from the server with a FULL load
    // (no tail, no merge, no backlog claim) instead of preserving suppression.
    if !endpoint.supports_goose() {
        return ReplayAsk {
            suppress: false,
            merge: false,
            tail: 0,
        };
    }
    if !ask.suppress {
        return ask;
    }
    let probed = probe_freshness(endpoint, key).await;
    let listed = host.freshness(key);
    let ask = ask_with_stamp(ask, &listed, probed.as_deref());
    // The server has moved on since the baseline the paint plan was built from,
    // so record the truth: the next plan reads this baseline instead of the
    // stale one that produced the (wrong) "fresh" verdict.
    if !ask.suppress {
        if let Some(stamp) = probed.as_deref().filter(|stamp| !stamp.is_empty() && *stamp != listed)
        {
            host.record_freshness(key, stamp);
        }
    }
    ask
}

/// The decision half of [`verified_ask`], pure so it can be read and tested
/// without a wire: `probed` is the server's own [`freshness_token`] (`None` when
/// the probe failed or the reply carried no count).
pub(crate) fn ask_with_stamp(ask: ReplayAsk, listed: &str, probed: Option<&str>) -> ReplayAsk {
    if !ask.suppress {
        return ask;
    }
    let Some(stamp) = probed.filter(|stamp| !stamp.is_empty()) else {
        // Suppression is the one operation that cannot learn from a bad
        // reply. Without an authoritative freshness probe, do not trust the
        // cache: take a full load and leave the old paint visibly provisional.
        return ReplayAsk {
            suppress: false,
            merge: false,
            tail: 0,
        };
    };
    if !listed.is_empty() && listed == stamp {
        return ask;
    }
    ReplayAsk {
        suppress: false,
        merge: true,
        tail: REPLAY_TAIL,
    }
}

// ---------------------------------------------------------------------------
// Cache paint policy (one decision for both transports)
// ---------------------------------------------------------------------------

/// How to paint a session's cached transcript and which wire load it owes.
pub(crate) struct PaintPlan {
    /// The cache is a settled, up-to-date copy: paint authoritatively and
    /// suppress the replay.
    pub suppress: bool,
    /// The cache is settled but stale: paint and merge a bounded tail.
    pub merge: bool,
    /// The STORE is already the newest copy of this session (a turn is being
    /// written into it), so nothing is painted and the wire is only asked to
    /// bind. See [`PaintPlan::bind_only`].
    pub keep: bool,
    /// How much history this load asks the wire for (`0` = the whole session).
    /// A bounded tail is what makes an open recent-first instead of a wait for
    /// the entire transcript.
    pub tail: usize,
    pub items: Option<Vec<crate::Item>>,
    /// Whether the cached transcript reaches the session's origin. A painted
    /// cache that does not still owes the server a page, even when it is fresh
    /// enough to suppress the replay.
    pub complete: bool,
}

/// Decide the paint from the cache stamp alone. `force` (a full refresh)
/// ignores freshness; `incomplete` (a store known to hold a cut-off turn) may
/// not anchor a merge.
pub(crate) fn plan_paint(
    cache: &crate::cache::CacheStore,
    key: &str,
    listed_at: &str,
    force: bool,
    incomplete: bool,
) -> PaintPlan {
    match cache.load_transcript(key) {
        Some((items, cached_at, complete)) => {
            let settled = !cached_at.is_empty();
            // An incomplete store may not be trusted as current either: a
            // dropped turn's cache is written with an empty stamp, but a
            // mid-turn save could still carry the server's stamp.
            let fresh =
                !force && !incomplete && settled && !listed_at.is_empty() && cached_at == listed_at;
            let merge = !force && settled && !fresh && !incomplete;
            PaintPlan {
                suppress: fresh,
                merge,
                keep: false,
                tail: first_tail(fresh, merge),
                items: Some(items),
                complete,
            }
        }
        None => PaintPlan {
            suppress: false,
            merge: false,
            keep: false,
            // Nothing to paint: ask for a bounded tail, not the whole session.
            tail: OPEN_TAIL,
            items: None,
            complete: false,
        },
    }
}

impl PaintPlan {
    /// The plan for a session the core is ALREADY writing into.
    ///
    /// This is not a cache verdict — it is the one case where the server cannot
    /// be the truth: goose persists a message only when it FINISHES, so a
    /// `session/load` replay can never contain the reply currently being
    /// streamed, and the replay's own supersede/`reset` deletes the rows we
    /// already hold (and clears the stream id, so the rest of the reply opens a
    /// new bubble mid-sentence). So: paint nothing, keep the store, and take a
    /// bind-only load.
    ///
    /// Measured 2026-11-21: switching away mid-reply and back left a chat with
    /// its prompt but no reply, or a reply that started a paragraph in.
    pub(crate) fn bind_only() -> Self {
        PaintPlan {
            suppress: true,
            merge: false,
            keep: true,
            tail: 1,
            items: None,
            complete: true,
        }
    }
}

/// Paint a plan into a store (the one implementation of the three modes).
///
/// `suppress`/`merge` are passed separately because they may be the VERIFIED
/// decision rather than the plan's original verdict (see [`load_with_plan`]).
pub(crate) fn apply_paint(store: &crate::transcript::TranscriptStore, plan: &PaintPlan) {
    apply_paint_decision(store, plan, plan.suppress, plan.merge);
}

fn apply_paint_decision(
    store: &crate::transcript::TranscriptStore,
    plan: &PaintPlan,
    suppress: bool,
    merge: bool,
) {
    // A kept store is authoritative: not painted, not cleared, and its cursor
    // left alone — it is the only copy of the turn being streamed.
    if plan.keep {
        return;
    }
    // The cache already knows whether it reaches the conversation's origin, so
    // the cursor is right from the first paint instead of waiting for the load
    // reply: a partial cache shows "there is more" and a complete one does not.
    // The reply corrects it either way.
    store.set_server_more(!plan.complete);
    match &plan.items {
        Some(items) if suppress => store.replace_rich_cached(items.clone(), false),
        Some(items) if merge => store.replace_rich_for_merge(items.clone()),
        Some(items) => store.replace_rich_cached(items.clone(), true),
        None => store.clear(),
    }
}

/// Owns the snapshot while `load_with_plan` paints and awaits verification.
/// The ordinary `ReplayGuard` starts only after that await, so cancellation
/// here needs its own rollback path. On the normal path ownership is handed to
/// `replay_held` before its first await.
pub(crate) struct VerificationGuard<'a> {
    host: &'a dyn DispatchHost,
    store: &'a crate::transcript::TranscriptStore,
    key: &'a str,
    snapshot_generation: Option<u64>,
    cache_claim: CacheInvalidationClaim,
}

impl<'a> VerificationGuard<'a> {
    pub(crate) fn new(
        host: &'a dyn DispatchHost,
        store: &'a crate::transcript::TranscriptStore,
        key: &'a str,
        cache_claim: CacheInvalidationClaim,
    ) -> Self {
        Self {
            host,
            store,
            key,
            snapshot_generation: store.replay_snapshot_token(),
            cache_claim,
        }
    }

    /// Fail if this connection closed or a newer open replaced the snapshot
    /// while verification was pending.
    pub(crate) fn ensure_current(&self, endpoint: &dyn ChatEndpoint) -> Result<(), AcpError> {
        if endpoint.is_closing() {
            return Err(endpoint.cancelled_error());
        }
        if let Some(generation) = self.snapshot_generation {
            if self.store.snapshot_generation() != generation {
                return Err(AcpError::internal_error()
                    .data("replay superseded by a newer open"));
            }
        }
        Ok(())
    }

    /// Transfer snapshot ownership to `replay_held`, which installs its guard
    /// before its first network await.
    pub(crate) fn disarm(&mut self) {
        self.snapshot_generation = None;
    }
}

impl Drop for VerificationGuard<'_> {
    fn drop(&mut self) {
        let Some(generation) = self.snapshot_generation else {
            return;
        };
        // A newer open may have installed a different snapshot (or discarded
        // this one) while this verifier was pending. Never roll back or end
        // that newer replay from an old connection's guard.
        if self.store.snapshot_generation() != generation {
            return;
        }
        // Keep live chunks out while the old view is restored, then clear the
        // suppression installed by the hold. `end_replay` is intentionally
        // paired with it even though begin_replay has not run yet.
        self.host.hold_replay_admission(self.key);
        self.store.rollback_replay_snapshot();
        self.host
            .cache_invalidation_claim(self.key, false, self.cache_claim.clone());
        self.host.end_replay(self.key);
        self.host.release_replay_admission(self.key);
        self.host.replay_cleanup(self.key);
    }
}

/// Open a session: paint its plan, then replay. ONE implementation for every
/// wire, and the load slot is claimed for the whole span — a paint that landed
/// while another load was mid-flight would leave that load's rows appended to a
/// transcript they do not belong to (see [`TranscriptStore::load_gate`]).
///
/// This is the entry point for a transport that decides paint and load
/// together (the roam peer, the remote-change resync). The main wire paints
/// before it dials, so its handshake calls [`replay_session`] directly.
#[cfg(test)]
pub(crate) async fn load_with_plan(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    store: &crate::transcript::TranscriptStore,
    key: &str,
    cwd: &str,
    plan: &PaintPlan,
) -> Result<Value, AcpError> {
    load_with_plan_claim(
        endpoint,
        host,
        store,
        key,
        cwd,
        plan,
        CacheInvalidationClaim::default(),
    )
    .await
}

pub(crate) async fn load_with_plan_claim(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    store: &crate::transcript::TranscriptStore,
    key: &str,
    cwd: &str,
    plan: &PaintPlan,
    cache_claim: CacheInvalidationClaim,
) -> Result<Value, AcpError> {
    let _load = store.begin_load().await;
    store.capture_replay_snapshot_if_missing();
    let mut verification = VerificationGuard::new(host, store, key, cache_claim);
    // PAINT FIRST, VERIFY SECOND. The plan's items are this client's own copy of
    // the chat and there is nothing to wait for; the probe decides whether the
    // REPLAY may be suppressed, not whether the rows are worth showing. Verifying
    // first put one `session/info` round trip — up to the 30 s control-call
    // timeout when a peer is slow to wake — in front of every FRESH-cache open,
    // which is the common case. That is the roam chat that sat blank on tap and
    // then "loaded from scratch", while the main wire (which paints before it
    // dials) came up instantly. A turn in flight (`keep`) paints nothing and is
    // never probed, exactly as before.
    apply_paint(store, plan);
    let ask = if plan.keep {
        ReplayAsk::bind_only()
    } else {
        verified_ask(
            endpoint,
            host,
            key,
            ReplayAsk {
                suppress: plan.suppress,
                merge: plan.merge,
                tail: plan.tail,
            },
        )
        .await
    };
    verification.ensure_current(endpoint)?;
    // The record an "it reloaded" report needs: was there a cache at all, what did
    // the plan believe, and what survived verification. A `cache=miss` is a cold
    // open (the replay is the only source), `plan(merge)` plus a gap note below is
    // a rebuild, and a `plan(suppress)` that stayed suppressed is the instant path.
    host.note(format!(
        "open {key}: cache={} plan(suppress={}, merge={}, keep={}, tail={}) \
         -> ask(suppress={}, merge={}, tail={})",
        if plan.items.is_some() { "hit" } else { "miss" },
        plan.suppress,
        plan.merge,
        plan.keep,
        plan.tail,
        ask.suppress,
        ask.merge,
        ask.tail
    ));
    // Only a verdict that MOVED owes a second paint: a downgrade has to re-arm
    // the rows already on screen as a MERGE base, which `replace_rich_for_merge`
    // does and the earlier plain paint did not. An unchanged verdict is already
    // painted, and re-painting it would flash the client for nothing.
    if ask.suppress != plan.suppress || ask.merge != plan.merge {
        apply_paint_decision(store, plan, ask.suppress, ask.merge);
    }
    // replay_held installs its own guard before its first network await. Hand
    // the existing snapshot to that guard rather than rolling it back here.
    replay_held(endpoint, host, store, key, cwd, ask, &mut verification).await
}

/// The `session/load` replay lifecycle after the paint — one implementation for
/// every wire.
///
/// The caller paints first (`apply_paint`) and owns everything transport-shaped
/// around this: binding the session id, surfacing config, reporting an open
/// failure. What lives HERE is only the part that must be identical everywhere:
///
///   1. begin the replay,
///   2. hold emissions, so a tail lands as ONE repaint instead of the history
///      streaming in from the top (grouse#18),
///   3. request the load with the tail the plan owes,
///   4. close the merge (`end_merge`): on a gap the cached prefix does not meet
///      the replayed tail, so clear and load the whole transcript,
///   5. release the hold and disarm the replay.
///
/// This used to be hand-written once per transport, and the copies drifted: the
/// peer's lost steps 2 and 4, so a reopened roam chat appended its replayed tail
/// on top of a silently truncated cache paint — recent prompts twice, the second
/// copy at the bottom. Anything sequenced around a `session/load` belongs in
/// this function, not in a transport.
///
/// `key` is the DISPLAY id; the endpoint strips its own prefix (`wire_id`).
pub(crate) async fn replay_session(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    store: &crate::transcript::TranscriptStore,
    key: &str,
    cwd: &str,
    suppress: bool,
    merge: bool,
) -> Result<Value, AcpError> {
    replay_session_claim(
        endpoint,
        host,
        store,
        key,
        cwd,
        suppress,
        merge,
        CacheInvalidationClaim::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)] // wire shape plus the owning refresh claim
pub(crate) async fn replay_session_claim(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    store: &crate::transcript::TranscriptStore,
    key: &str,
    cwd: &str,
    suppress: bool,
    merge: bool,
    cache_claim: CacheInvalidationClaim,
) -> Result<Value, AcpError> {
    let _load = store.begin_load().await;
    store.capture_replay_snapshot_if_missing();
    let mut verification = VerificationGuard::new(host, store, key, cache_claim);
    if endpoint.is_closing() {
        return Err(endpoint.cancelled_error());
    }
    // Set the initial gates before the verification probe. replay_held sets
    // the final values again after verification, before session/load starts.
    endpoint.set_replay_gates(suppress, merge);
    let mut ask = ReplayAsk::for_mode(suppress, merge);
    // Cold resume used to take the plan's "fresh cache" word for it and drop the
    // replay, so messages another client wrote while the app was closed were
    // silently missing. Use the SAME verification as every other load. The one
    // exception is a live turn: the main wire's bind-only path passes
    // `suppress=true` with no merge, and the store — not the server — is the
    // newest copy there. Probing it could downgrade a bind to a merge and
    // truncate the reply being streamed, which is exactly what bind-only exists
    // to prevent (`PaintPlan::bind_only`).
    if !(ask.suppress && host.turn_in_flight(key)) {
        ask = verified_ask(endpoint, host, key, ask).await;
    }
    verification.ensure_current(endpoint)?;
    replay_held(endpoint, host, store, key, cwd, ask, &mut verification).await
}

/// [`replay_session`]'s body, for callers already holding the load slot.
/// Ends a replay that never finished.
///
/// `begin_replay` puts the session in `state.replaying` and the store into a held
/// state; both are undone by the code below, but ONLY if this future runs to the end.
/// When it does not — the peer's link dies under the load, the task is dropped, the
/// process is tearing down — nothing cleans up, and the core then believes a replay is
/// still in flight for that session **forever**:
///
/// - `refresh_session(Full)` returns immediately (`state.replaying.contains`), so a
///   chat that had one interrupted replay can never be force-reloaded again;
/// - the client's reload bar, set when the user asked, never gets a `done` event and
///   spins with nothing to report.
///
/// A cancelled await is not an edge case on roam — it is what a laptop going to sleep
/// looks like — which is why this is a drop guard rather than more `if let Err` arms.
struct ReplayGuard<'a> {
    host: &'a dyn DispatchHost,
    store: &'a crate::transcript::TranscriptStore,
    key: &'a str,
    /// `end_replay` is still owed to the host.
    ends: bool,
    /// The store's emissions are still held.
    holds: bool,
    /// A merge gate we armed and have not yet closed with `end_merge()`.
    merge: bool,
    /// Snapshot owned by this replay. A newer open invalidates cleanup too.
    snapshot_generation: Option<u64>,
    /// Full-refresh invalidation claim captured when this replay started.
    cache_claim: CacheInvalidationClaim,
}

impl Drop for ReplayGuard<'_> {
    fn drop(&mut self) {
        if self.snapshot_generation.is_some_and(|generation| {
            self.store.snapshot_generation() != generation
        }) {
            return;
        }
        let needs_cleanup = self.ends || self.holds || self.merge;
        if needs_cleanup {
            // Close admission before restoring the snapshot. A live chunk must
            // not be accepted and then dropped when the old view is restored.
            self.host.hold_replay_admission(self.key);
        }
        if self.merge {
            // Every exit owes `end_merge()`: leaving the store armed lets a
            // later chunk truncate it at an anchor from this abandoned load.
            let _ = self.store.end_merge();
        }
        if self.holds {
            // A failed or cancelled load did not settle the cache paint.
            self.store.release_held_replay_with_status(false);
        }
        if self.ends {
            self.host.end_replay(self.key);
        }
        if needs_cleanup {
            self.host
                .cache_invalidation_claim(self.key, false, self.cache_claim.clone());
            // `end_replay` above clears the ordinary suppression flag. Keep the
            // separate rollback hold until the snapshot and replay state are
            // both restored, so a live chunk cannot slip in between those two
            // operations and then be erased by the snapshot restore.
            self.host.release_replay_admission(self.key);
            // Flush only after rollback and the hold are gone. Otherwise a
            // queued prompt can write into the abandoned replay or scratch page.
            self.host.replay_cleanup(self.key);
        }
    }
}

/// How much history a `session/load` reply withheld: `_meta.replaySkipped` is
/// the index the replay started at, so it is exactly the backlog a page can
/// still fetch. Absent (or zero) means the store has the whole session.
pub(crate) fn replay_skipped(reply: &Value) -> usize {
    reply
        .get("_meta")
        .and_then(|meta| meta.get("replaySkipped"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

fn authoritative_empty_reply(
    goose: bool,
    zero_rows: bool,
    backlog: Option<usize>,
) -> bool {
    zero_rows && goose && backlog == Some(0)
}

async fn replay_held(
    endpoint: &dyn ChatEndpoint,
    host: &dyn DispatchHost,
    store: &crate::transcript::TranscriptStore,
    key: &str,
    cwd: &str,
    ask: ReplayAsk,
    verification: &mut VerificationGuard<'_>,
) -> Result<Value, AcpError> {
    verification.ensure_current(endpoint)?;
    let ReplayAsk {
        mut suppress,
        mut merge,
        mut tail,
    } = ask;
    // A plain ACP endpoint does not honour `_meta.replayTail` / report
    // `_meta.replaySkipped`. A tail request would either be ignored (the server
    // replays everything anyway) or silently truncate. Do a SAFE FULL LOAD for
    // any load that would otherwise ask for a bounded window or merge: no tail,
    // no merge, no backlog claim. Only the live-turn bind-only path keeps its
    // one-message suppression; a fresh-cache suppression was already converted
    // to a full load by `verified_ask`.
    let goose = endpoint.supports_goose();
    if !goose {
        // Every plain load omits Goose replay metadata. A live-turn bind-only
        // load keeps its suppression (so replayed rows cannot overwrite the
        // live store) but asks for no tail at all; other plain loads become a
        // provisional full rebuild.
        if !suppress {
            store.downgrade_merge_to_provisional();
        }
        merge = false;
        tail = 0;
    }
    // `0` = the whole session (`first_tail` says which mode wants that).
    //
    // Otherwise the tail is a LOWER BOUND on what the replay must cover: it
    // REPLACES the rows it covers, so asking for less than the store already
    // holds would truncate the transcript. That is exactly what a reconnect
    // resumes — a store that is already full — so the ask grows to the store
    // (whose rows are an upper bound on messages, since one message can split
    // into a bubble per tool call) plus one page of fresh tail.
    let mut asked = if tail == 0 || suppress || merge {
        tail
    } else {
        tail.max(store.len() + OPEN_TAIL)
    };
    let mut tail = if asked == 0 { None } else { Some(asked) };
    // Only an open with nothing on screen reports progress: a suppressed load
    // is silent already, and a merge runs behind the cache paint.
    if merge {
        host.quiet_replay(key);
    }
    // Keep the exact baseline used for this suppression. A session/list or
    // probe can update the host baseline while the load is in flight; the
    // post-load check must compare against THIS load's baseline, not a newer
    // value that would make a stale cache look current again.
    let suppression_baseline = if suppress { host.freshness(key) } else { String::new() };
    // Verification may have changed the paint decision. Publish the final
    // gates before any replay chunk can arrive on the wire.
    endpoint.set_replay_gates(suppress, merge);
    host.begin_replay(key, suppress);
    store.hold_emissions(true);
    if merge {
        // Re-arm the paint as a merge base even when it was applied BEFORE the
        // verification decided to merge (the main wire paints in
        // `Core::open_session_inner`, then probes in its handshake). Without
        // this `end_merge()` below sees no merge gate, and the overlapping tail
        // is APPENDED to rows the client already has: the newest turn twice.
        // `replace_rich` is a no-op for identical rows, so this cannot re-paint
        // a merge that was already armed by `apply_paint_decision`.
        store.replace_rich_for_merge(store.rich_transcript());
    }
    // A kept cache paint that already reaches the conversation's origin (the
    // cache file said so, `apply_paint`). Read BEFORE the load: the reply's
    // `replaySkipped` is counted from the tail this load asked for, not from
    // what the store holds.
    let mut painted_to_origin = (suppress || merge) && !store.is_empty() && !store.server_more();
    verification.ensure_current(endpoint)?;
    let mut guard = ReplayGuard {
        host,
        store,
        key,
        ends: true,
        holds: true,
        merge,
        snapshot_generation: verification.snapshot_generation,
        cache_claim: verification.cache_claim.clone(),
    };
    // ReplayGuard now owns rollback and admission cleanup. Verification must
    // not also roll back if this load is cancelled after this point.
    verification.disarm();
    let mut full_retry = false;
    let reply = loop {
        let reply = match load_request(endpoint, key, cwd, tail).await {
            Ok(reply) => reply,
            // The rows on screen are still the cache paint, which is what the client
            // should keep for a failed load. The guard disarms the merge, releases the
            // hold and ends the replay, so the chat can be reloaded again.
            Err(error) => return Err(error),
        };
        // A suppression can only discard rows if the server was unchanged for
        // the whole load. Check once more after the reply: a write from another
        // ACP connection can land between the pre-load probe and this response.
        // The retry is a bounded merge (or a full load only when freshness
        // cannot be proved), never an unconditional full-history reload.
        if suppress && goose && !host.turn_in_flight(key) {
            let probed = probe_freshness(endpoint, key).await;
            let post = ask_with_stamp(
                ReplayAsk::bind_only(),
                &suppression_baseline,
                probed.as_deref(),
            );
            if !post.suppress {
                host.note(format!(
                    "open {key}: suppressed load moved during verification; retrying with tail={}",
                    post.tail
                ));
                if merge {
                    let _ = store.end_merge();
                }
                suppress = post.suppress;
                merge = post.merge;
                asked = if post.tail == 0 || post.suppress || post.merge {
                    post.tail
                } else {
                    post.tail.max(store.len() + OPEN_TAIL)
                };
                tail = if asked == 0 { None } else { Some(asked) };
                // A mode change must replace any client-side shelf as well as
                // the core store. Otherwise an identical cached paint can be
                // suppressed while the phone keeps showing its older rows.
                store.mark_unpainted();
                if merge {
                    store.replace_rich_for_merge(store.rich_transcript());
                } else {
                    store.clear();
                }
                guard.merge = merge;
                painted_to_origin = false;
                endpoint.set_replay_gates(suppress, merge);
                host.restart_replay(key, suppress);
                continue;
            }
        }
        let rows = host.replay_row_count(key);
        let requested = tail.unwrap_or(0);
        let has_backlog_metadata = reply
            .get("_meta")
            .and_then(|meta| meta.get("replaySkipped"))
            .and_then(Value::as_u64)
            .is_some();
        let ambiguous_bounded_reply = goose
            && !suppress
            && tail.is_some()
            && !has_backlog_metadata
            && requested > 0
            && rows.is_some_and(|rows| rows == 0 || rows >= requested);
        if ambiguous_bounded_reply && !full_retry {
            // A tail without its backlog marker cannot prove that older history
            // is absent. Retry once as a full load, keeping the original
            // snapshot and the session's replay gate closed to queued prompts.
            full_retry = true;
            if merge {
                let _ = store.end_merge();
                guard.merge = false;
            }
            store.clear();
            host.restart_replay(key, false);
            suppress = false;
            merge = false;
            tail = None;
            asked = 0;
            painted_to_origin = false;
            continue;
        }
        break reply;
    };
    let replay_rows = host.replay_row_count(key);
    let zero_rows = !suppress && replay_rows == Some(0);
    let backlog = reply
        .get("_meta")
        .and_then(|meta| meta.get("replaySkipped"))
        .and_then(Value::as_u64)
        .map(|skipped| skipped as usize);
    // Only Goose's explicit replaySkipped marker can prove that a zero-row
    // bounded reply reached the origin. In particular, replaySkipped: 0 is
    // authoritative empty, while an absent or malformed marker is not: a plain
    // ACP server (or a server that ignored the request) can answer successfully
    // with no rows and leave the old paint looking valid. Keep that paint
    // retryable instead of certifying it or deleting its cache.
    let authoritative_empty = authoritative_empty_reply(goose, zero_rows, backlog);
    let empty_replay = zero_rows && !authoritative_empty;
    if authoritative_empty {
        // The server explicitly returned an empty transcript (including a
        // bounded reply with replaySkipped: 0). Clear stale paint and settle it.
        store.clear();
    }
    // Merge gap: the tail started past the cached prefix, so extending the cache
    // would leave a hole. Keep the tail — the newest part of the chat, correct on
    // its own — and drop the cache in front of it; the reply's `replaySkipped`
    // below marks the rest as the server's backlog, which the background fill
    // pages in while the user reads. No whole-session reload, no progress bar.
    let gap = merge && store.end_merge();
    guard.merge = false;
    if gap && !empty_replay {
        let kept = store.keep_merge_tail();
        host.note(format!(
            "open {key}: merge gap — the replayed tail did not meet the cached prefix; \
             {} the newest {asked} messages, older history pages in behind them",
            if kept {
                "showing"
            } else {
                "no rows arrived, keeping the cache instead of"
            }
        ));
    } else if gap {
        host.note(format!(
            "open {key}: merge returned no rows; retaining the old paint as stale and requiring a full retry"
        ));
    }
    // Tell the host how much history the server still holds BEFORE the paint is
    // released: a bounded replay leaves a backlog, and the cursor that paint
    // emits must already account for it — otherwise a client that drains the
    // history (a hard reload) sees "nothing older" for one frame and stops.
    // `note_backlog` also starts the background fill.
    //
    // A suppressed load asks for ONE message, so the server reports all the rest
    // as skipped — rows the cache paint already holds. Taking that as a backlog
    // marked every unchanged chat "more history on the server" and started a
    // fill that re-fetched the whole conversation behind a chat that was already
    // complete (and re-saved it, and spliced in a second copy of any row the
    // server names differently). Only a gap makes the server's count the truth.
    let skipped = if empty_replay || !goose || (painted_to_origin && !gap) {
        // A plain ACP endpoint sends no `_meta.replaySkipped`: we cannot know
        // whether older history exists, so claim none (no `has_older`, no
        // background backfill). A suppressed load already covers this.
        0
    } else {
        replay_skipped(&reply)
    };
    host.replay_backlog(key, skipped, asked);
    // A load that ANSWERED settles the store against the server, so a chat left
    // `incomplete` by a dropped turn is no longer owed a full replay on every
    // open — its cache can be stamped settled from now on. Not while a turn is
    // in flight: the store is then the authority, not this replay (see
    // `PaintPlan::bind_only`). This is the second half of "it reloads the whole
    // chat on every open": `incomplete` was set on send and only a clean
    // `finish_turn` cleared it, so a turn whose reply was released by
    // `turn_lost` left the flag set for the life of the process.
    if empty_replay {
        // An empty reply can mean an empty server transcript, but it can also
        // mean a server ignored a bounded request. Never certify the old paint
        // from that ambiguity: retain it as cached/unstamped and force a full
        // retry on the next open.
        host.mark_incomplete(key);
    } else if !host.turn_in_flight(key) {
        host.clear_incomplete(key);
    }
    // The replay is in: paint the newest window (or the empty transcript) once.
    if empty_replay {
        store.release_held_replay_with_cache_status(true, true);
    } else {
        store.release_held_replay();
    }
    guard.holds = false;
    // The progress bar belongs to the WHOLE load: a merge that had to rebuild is
    // still loading, and ending it here (as this did) let the bar finish while the
    // rebuild was still running — then the screen changed after "loading" was over.
    guard.ends = false;
    host.cache_invalidation_claim(key, !empty_replay, guard.cache_claim.clone());
    host.end_replay(key);
    host.replay_cleanup(key);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::authoritative_empty_reply;

    #[test]
    fn only_an_explicit_zero_backlog_settles_an_empty_replay() {
        assert!(authoritative_empty_reply(true, true, Some(0)));
        assert!(!authoritative_empty_reply(true, true, None));
        assert!(!authoritative_empty_reply(true, true, Some(1)));
        assert!(!authoritative_empty_reply(false, true, Some(0)));
        assert!(!authoritative_empty_reply(true, false, Some(0)));
    }
}
