// SPDX-License-Identifier: AGPL-3.0-or-later

//! Following a turn this client did not start (grouse#62).
//! The facade, records and shared state stay in `lib.rs`; this module
//! contributes inherent `impl Core` methods only.
//!
//! goose streams a turn to the connection that sent its prompt, and to no one
//! else. A client that opens the chat while that turn runs — the same user on
//! another device — is told one thing, by `session/info`: a run id. Nothing
//! arrives after that: no rows, and no end.
//!
//! Measured against a live server on 2026-12-09 with two connections: the second
//! adopted the run on open, showed the chat as working, and was still showing it
//! 150 s later, long after the first connection had gone and the server had
//! dropped the run. Only reopening the chat cleared it.
//!
//! So an adopted run is FOLLOWED by asking again: the same probe every
//! [`FOLLOW_EVERY`]. While the run is live, messages goose has persisted since the
//! last look (it saves each one as it completes) are merged in, so the turn's
//! steps appear as they finish. When the server stops reporting the run, the
//! tail is merged one last time and the turn ends exactly as the server's own
//! run-end notification would have ended it.
//!
//! Also measured that day: goose CANCELS a run when the connection that started
//! it closes, and keeps nothing of the unfinished reply. A client that drops
//! mid-turn on the main wire therefore has no run to come back to; this module
//! is for a run on another connection (a second device, or a roam peer whose
//! own link to goose stayed up).

use super::*;

/// How often a followed run is asked about.
const FOLLOW_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// One answer about a followed run.
struct RunProbe {
    /// The run the server reports for the chat; empty when it reports none.
    declared: String,
    updated_at: String,
    message_count: i64,
}

impl Core {
    /// Follow `run`, which a probe found running in `key`, until it ends.
    ///
    /// Only for a run nothing streams to this client. The first live row that
    /// arrives for `key` takes it off the list (`DispatchHost::accepts_chat`): a
    /// stream that reaches us ends with its own notification, and merging a
    /// replayed tail over rows that are still being written would cut off the
    /// message in progress (it is not on the server until it finishes).
    pub(crate) fn follow_adopted_run(&self, key: &str, run: &str) {
        // Do not record a follower unless a polling task can actually be
        // started. An owner-less observation must remain retryable: marking
        // `unstreamed_runs` here would make every later call take the
        // already-following early return after an owner appears.
        if self.owner_for(key).is_none() {
            return;
        }
        // Several probes can observe the same run while a load is finishing.
        // Start one follower, not one polling task per observation.
        let already_following = {
            let mut state = self.inner.state.lock();
            if state.unstreamed_runs.get(key).map(String::as_str) == Some(run) {
                true
            } else {
                state
                    .unstreamed_runs
                    .insert(key.to_string(), run.to_string());
                false
            }
        };
        if already_following {
            return;
        }
        self.note(format!(
            "run-follow {key} run={run}: no stream here, asking every {}s",
            FOLLOW_EVERY.as_secs()
        ));
        let core = self.clone();
        let key = key.to_string();
        let run = run.to_string();
        crate::roam::runtime().spawn(async move {
            core.follow_until_ended(&key, &run).await;
            let mut state = core.inner.state.lock();
            if state.unstreamed_runs.get(&key) == Some(&run) {
                state.unstreamed_runs.remove(&key);
            }
        });
    }

    /// Start following a run owned by another connection, if it is not already
    /// being followed. A local prompt records `turn_mark` before it goes on the
    /// wire; that mark is the evidence that this client owns the live stream.
    /// Owner-less calls are deliberately left unmarked so a later probe with
    /// an owning endpoint can start the follower.
    pub(crate) fn ensure_followed_run(&self, key: &str, run: &str) {
        let needed = {
            let state = self.inner.state.lock();
            state.active_runs.get(key).map(String::as_str) == Some(run)
                && state.unstreamed_runs.get(key).map(String::as_str) != Some(run)
                && !state.turn_mark.contains_key(key)
        };
        if needed {
            self.follow_adopted_run(key, run);
        }
    }

    /// Whether `key`'s turn is one being followed (it runs on another connection).
    pub(crate) fn follows_a_run(&self, key: &str) -> bool {
        self.inner.state.lock().unstreamed_runs.contains_key(key)
    }

    /// Whether a turn is being STREAMED into `key`'s store: the one state in
    /// which the store is newer than the server, so an open or a reload must
    /// keep it and only bind (`PaintPlan::bind_only`).
    ///
    /// A followed run is in flight but not streamed here. Its store holds
    /// nothing the server lacks, so it loads like any other chat. Treating it
    /// as streamed is what made a reload fetch nothing: found on a phone on
    /// 2026-12-09, where a roam chat that had adopted a run answered two
    /// reloads with "turn in flight — keeping the live store" and never showed
    /// the messages another client had sent.
    pub(crate) fn turn_streams_here(&self, key: &str) -> bool {
        let state = self.inner.state.lock();
        state.in_flight.contains(key) && !state.unstreamed_runs.contains_key(key)
    }

    async fn follow_until_ended(&self, key: &str, run: &str) {
        // The message count the store was last brought up to.
        let mut seen: Option<i64> = None;
        loop {
            tokio::time::sleep(FOLLOW_EVERY).await;
            if !self.follows(key, run) {
                return;
            }
            // A failed probe says nothing about the run. A link that is down ends
            // the turn itself if it stays down (`turn_lost`).
            let Some(probe) = self.probe_run(key).await else {
                continue;
            };
            // A stream, or the run's end, may have arrived while we asked.
            if !self.follows(key, run) {
                return;
            }
            let held = *seen.get_or_insert_with(|| {
                let state = self.inner.state.lock();
                state.message_counts.get(key).copied().unwrap_or(probe.message_count)
            });
            let running = probe.declared == run;
            if probe.message_count != held || !running {
                if !self.merge_tail(key).await {
                    continue; // not caught up: ask again before ending anything
                }
                seen = Some(probe.message_count);
                self.record_probe(key, &probe);
            }
            if running {
                continue;
            }
            // Other probes may start a run and never end one, because their
            // snapshot can predate the notification that reported it. This one
            // was asked for AFTER the server itself reported `run`, so an answer
            // without it can only mean the run is over.
            if !self.follows(key, run) {
                return;
            }
            self.note(format!(
                "run-follow {key} run={run}: the server no longer reports it, ending the turn"
            ));
            crate::session::DispatchHost::active_run(self, key.to_string(), String::new());
            // Another run may already have taken its place.
            self.adopt_probed_run(key, Some(probe.declared));
            return;
        }
    }

    /// Whether `run` is still the run being followed in `key`.
    fn follows(&self, key: &str, run: &str) -> bool {
        let state = self.inner.state.lock();
        !state.user_disconnect
            && state.active_runs.get(key).map(String::as_str) == Some(run)
            && state.unstreamed_runs.get(key).map(String::as_str) == Some(run)
    }

    /// Ask the server about `key`. `None` when the link is down, the request
    /// failed, or this server does not report runs at all.
    async fn probe_run(&self, key: &str) -> Option<RunProbe> {
        let owner = self.owner_for(key)?;
        if !owner.supports_goose() {
            return None;
        }
        let params = json!({ "sessionId": owner.wire_id(key) });
        let reply =
            crate::session::request(owner.as_ref(), "_goose/unstable/session/info", params)
                .await
                .ok()?;
        let session = reply.get("session")?;
        Some(RunProbe {
            declared: crate::session::dispatch::declared_run_in_info(session)?,
            updated_at: session
                .get("updatedAt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            message_count: session
                .pointer("/_meta/messageCount")
                .and_then(Value::as_i64)
                .unwrap_or(-1),
        })
    }

    /// Fetch `key`'s recent tail and merge it into the rows already held: the
    /// stale-cache open's load, with nothing repainted first.
    async fn merge_tail(&self, key: &str) -> bool {
        let Some(owner) = self.owner_for(key) else {
            return false;
        };
        // The folder the open itself loaded this chat with (`session/load` rewrites
        // the session's folder from what it is sent, so this must not differ). A
        // peer knows its own; the main wire's rule is `resolve_cwd`, which can
        // block on a probe and so runs off the runtime's workers.
        let known = owner.session_cwd(key).filter(|cwd| !cwd.is_empty());
        let cwd = match known {
            Some(cwd) => cwd,
            None if key.starts_with(crate::session::ROAM_PREFIX) => return false,
            None => {
                let core = self.clone();
                let key = key.to_string();
                tokio::task::spawn_blocking(move || core.resolve_cwd(&key))
                    .await
                    .unwrap_or_default()
            }
        };
        if cwd.is_empty() {
            return false;
        }
        owner.reset_replay_gates();
        let store = self.store_for(key);
        crate::session::replay_session(owner.as_ref(), self, &store, key, &cwd, false, true)
            .await
            .is_ok()
    }

    /// The store now holds what `probe` counted: the same bookkeeping the stamp
    /// probe does after a load (`Core::refresh_stamp`). Without the baseline, the
    /// touch the server sends for our own `session/load` reads as a remote change
    /// and the tail is fetched a second time.
    fn record_probe(&self, key: &str, probe: &RunProbe) {
        if probe.message_count < 0 {
            return;
        }
        let mut state = self.inner.state.lock();
        let token = crate::session::freshness_token(probe.message_count);
        if !token.is_empty() {
            state.session_freshness.insert(key.to_string(), token);
        }
        state.message_counts.insert(key.to_string(), probe.message_count);
        if !probe.updated_at.is_empty() {
            state
                .sync_stamps
                .insert(key.to_string(), (probe.updated_at.clone(), probe.message_count));
        }
    }
}

/// How many chats one presence probe may ask about (grouse#62, tier 2). The client
/// sends what its list shows; the core bounds the work so a drawer with 400 chats
/// cannot turn an open into 400 round trips.
const PRESENCE_PROBE_MAX: usize = 5;

/// Minimum gap between two probes of the SAME chat. A session list refresh, a
/// drawer reopen and a foreground return all ask at once; the answer for a chat
/// asked seconds ago is not worth another round trip.
const PRESENCE_PROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

impl Core {
    /// Ask the server whether any of `session_ids` has a run in flight, and let the
    /// existing adoption path mark it (grouse#62, tier 2).
    ///
    /// The client only says which chats are on screen (drawer open, sidebar visible);
    /// the core owns the cap, the per-chat interval and the routing, so presence works
    /// the same for the main wire and every roam peer with no client wire logic. A run
    /// found here goes through `adopt_probed_run` — the SAME path the open/resync probe
    /// uses: start-only (a probe never settles a live turn), the 3 s follower, and
    /// `on_active_run`, which is what the clients' list markers already listen to. A
    /// chat the probe says nothing about is left alone; presence only ever ADDS a
    /// marker, so an unprobed chat is never shown as idle by mistake.
    pub(crate) fn probe_active_runs_impl(&self, session_ids: Vec<String>) {
        // A WHOLE-CALL throttle first: a drawer open, a list refresh and a foreground
        // return can arrive within a second of each other, and probing a fresh slice of
        // the list each time would walk the whole drawer. One batch per window.
        {
            let mut state = self.inner.state.lock();
            if state
                .presence_probe_at
                .is_some_and(|at| at.elapsed() < PRESENCE_PROBE_EVERY)
            {
                return;
            }
            state.presence_probe_at = Some(std::time::Instant::now());
        }
        let mut seen = Vec::new();
        let mut batch = Vec::new();
        for id in session_ids {
            if id.is_empty() || batch.len() >= PRESENCE_PROBE_MAX {
                continue;
            }
            // One id per chat: a list can repeat a row across project sections.
            if seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let recently = {
                let state = self.inner.state.lock();
                state
                    .presence_probed_at
                    .get(&id)
                    .is_some_and(|at| at.elapsed() < PRESENCE_PROBE_EVERY)
            };
            if !recently {
                batch.push(id);
            }
        }
        if batch.is_empty() {
            return;
        }
        {
            let mut state = self.inner.state.lock();
            let now = std::time::Instant::now();
            for id in &batch {
                state.presence_probed_at.insert(id.clone(), now);
            }
        }
        for id in batch {
            let Some(owner) = self.owner_for(&id) else {
                continue;
            };
            if !owner.supports_goose() {
                continue;
            }
            let params = json!({ "sessionId": owner.wire_id(&id) });
            let core = self.clone();
            crate::roam::runtime().spawn(async move {
                let reply = crate::session::request(
                    owner.as_ref(),
                    "_goose/unstable/session/info",
                    params,
                )
                .await
                .ok();
                let declared = reply
                    .as_ref()
                    .and_then(|reply| reply.get("session"))
                    .and_then(crate::session::dispatch::declared_run_in_info);
                if declared.as_deref().is_some_and(|run| !run.is_empty()) {
                    core.note(format!(
                        "presence {id}: run {} found by the drawer probe",
                        declared.as_deref().unwrap_or("")
                    ));
                    // Same rule as every other probe: starts a run, never ends one.
                    core.adopt_probed_run(&id, declared);
                }
            });
        }
    }
}
