// SPDX-License-Identifier: AGPL-3.0-or-later

//! Connection lifecycle, status machine, reconnect timers and generation-bound hooks.
//! The facade, records and shared state stay in `lib.rs`; this module
//! contributes inherent `impl Core` methods only. Behaviour is unchanged.

use super::*;

fn retain_roam_map<T>(map: &mut HashMap<String, T>) {
    map.retain(|key, _| key.starts_with(crate::session::ROAM_PREFIX));
}

fn retain_roam_set(set: &mut HashSet<String>) {
    set.retain(|key| key.starts_with(crate::session::ROAM_PREFIX));
}

/// Hidden side-channel slots use `labels:`/`advisor:` for the main endpoint and
/// append the peer label for a Roam endpoint.
fn retain_peer_slots<T>(map: &mut HashMap<String, T>) {
    map.retain(|slot, _| !slot.ends_with(':'));
}

fn retain_peer_slot_set(set: &mut HashSet<String>) {
    set.retain(|slot| !slot.ends_with(':'));
}

impl Core {
    fn cancelled_connection(
        &self,
        config: ServerConfig,
        spec: ConnectSpec,
    ) -> (
        Arc<crate::spine::Conn>,
        oneshot::Receiver<Result<(), String>>,
    ) {
        let (conn, ready_rx) = crate::spine::Conn::new(
            self.inner.listener.clone(),
            self.inner.hub.clone(),
            self.host(),
            config,
            spec,
        );
        conn.cancel_before_start();
        (conn, ready_rx)
    }

    pub(crate) fn cache_claim_is_current(&self, session_id: &str, claim: &CacheInvalidationClaim) -> bool {
        if claim.token == 0 {
            return false;
        }
        let state = self.inner.state.lock();
        state.conn_gen == claim.generation
            && state.opening.get(session_id).is_some_and(|(token, generation)| {
                *generation == claim.generation && Some(*token) == claim.open_token
            })
            && state.pending_cache_invalidation.get(session_id) == Some(claim)
            && self.inner.cache.endpoint().as_deref() == claim.endpoint.as_deref()
    }

    /// Build a fresh connection: gracefully shut down any current one, wire
    /// the hooks, register the conn for the unstable shim, and spawn the
    /// connection task. Returns the conn and the ready receiver (the bounded
    /// `connect()` waits on it; reconnect/timer paths ignore it).
    pub(crate) fn connect_impl(
        &self,
        config: ServerConfig,
        spec: ConnectSpec,
        suppress_replay: bool,
        merge_replay: bool,
    ) -> (
        Arc<crate::spine::Conn>,
        oneshot::Receiver<Result<(), String>>,
    ) {
        self.connect_impl_with_claim(
            config,
            spec,
            suppress_replay,
            merge_replay,
            CacheInvalidationClaim::default(),
        )
    }

    pub(crate) fn connect_impl_with_claim(
        &self,
        config: ServerConfig,
        spec: ConnectSpec,
        suppress_replay: bool,
        merge_replay: bool,
        cache_claim: CacheInvalidationClaim,
    ) -> (
        Arc<crate::spine::Conn>,
        oneshot::Receiver<Result<(), String>>,
    ) {
        self.connect_with(
            config,
            spec,
            suppress_replay,
            merge_replay,
            true,
            cache_claim,
        )
    }

    /// [`Self::connect_impl`], saying whether this is a FRESH connect (someone
    /// asked for the wire) or one try of the reconnect loop.
    ///
    /// Only a fresh connect restarts the backoff. The loop's own tries came
    /// through `connect_impl` too, which zeroed the attempt count each time: the
    /// delay never grew past 500 ms and "give up after 6" was unreachable. Read
    /// off a phone away from its server on 2026-12-09 — 120 dials a minute,
    /// in the background, for as long as the process lived.
    fn connect_with(
        &self,
        config: ServerConfig,
        spec: ConnectSpec,
        suppress_replay: bool,
        merge_replay: bool,
        fresh: bool,
        cache_claim: CacheInvalidationClaim,
    ) -> (
        Arc<crate::spine::Conn>,
        oneshot::Receiver<Result<(), String>>,
    ) {
        // Endpoint identity, generation, and main-state replacement are one
        // critical section. List publication and cache invalidation take the
        // same lock, so neither can interleave with this transition.
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        let endpoint = format!(
            "{}://{}:{}",
            if config.use_tls { "wss" } else { "ws" },
            config.host, config.port
        );
        let previous_endpoint = self.inner.cache.endpoint();
        let endpoint_changed = previous_endpoint
            .as_deref()
            .is_some_and(|previous| previous != endpoint.as_str());
        let seed_directory = previous_endpoint.is_none() || endpoint_changed;
        if self
            .inner
            .endpoint_transitioning
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            drop(_endpoint_guard);
            self.emit_status(ConnectionStatus::Error {
                message: "endpoint change in progress; retry the connection".to_string(),
            });
            return self.cancelled_connection(config, spec);
        }
        if let ConnectSpec::Resume { session_id, .. } = &spec {
            if cache_claim.token != 0
                && (cache_claim.endpoint.as_deref() != Some(endpoint.as_str())
                    || !self.cache_claim_is_current(session_id, &cache_claim))
            {
                drop(_endpoint_guard);
                session::DispatchHost::cache_invalidation_claim(
                    self,
                    session_id,
                    false,
                    cache_claim.clone(),
                );
                self.endpoint_change_open_failed(session_id);
                return self.cancelled_connection(config, spec);
            }
        }
        self.inner
            .endpoint_transitioning
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let gen = {
            let mut state = self.inner.state.lock();
            state.conn_gen += 1;
            let gen = state.conn_gen;
            // The handshake announces one successful bind on Ready. A Resume
            // names the session the UI asked for; a New learns its id from the
            // reply (and only announces one that actually became the display).
            // An attaching wire binds nothing and watches nothing.
            state.open_watch = match &spec {
                ConnectSpec::Resume { session_id, .. } => Some(OpenWatch {
                    gen,
                    expected: Some(crate::session::display_id(None, session_id)),
                }),
                ConnectSpec::New { .. } => Some(OpenWatch {
                    gen,
                    expected: None,
                }),
                ConnectSpec::Attach => None,
            };
            gen
        };
        // Graceful teardown of any previous wire.
        if let Some(old) = self.inner.conn.lock().take() {
            old.shutdown();
        }
        if let Some(task) = self.inner.conn_task.lock().take() {
            drop(task); // the old task finishes after its graceful close
        }

        let pending_project = match &spec {
            ConnectSpec::New { project_id, .. }
                if self.projects_enabled() && self.features() && self.grouse_tools_enabled() =>
            {
                project_id.clone()
            }
            _ => None,
        };
        *self.inner.pending_project.lock() = pending_project;
        let host = self.host();
        let (conn, ready_rx) = crate::spine::Conn::new(
            self.inner.listener.clone(),
            self.inner.hub.clone(),
            host,
            config.clone(),
            spec,
        );
        conn.set_generation(gen);
        conn.set_cache_claim(cache_claim);
        conn.set_features(self.features());
        conn.set_projects(
            self.projects_enabled() && self.features() && self.grouse_tools_enabled(),
        );
        conn.set_project_tags(
            self.inner
                .project_tags
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        conn.set_suppress_replay(suppress_replay);
        conn.set_merge_replay(merge_replay);
        // Every hook is generation-bound. A superseded wire can still deliver a
        // handshake failure, config reply or terminal status after the new one
        // is live; without the guard it rewinds the new wire's state machine.
        conn.set_on_status(self.status_hook(gen));
        conn.set_on_open_failed(self.open_failed_hook(gen));
        conn.set_on_config(self.config_hook(gen));
        conn.set_on_ended(self.ended_hook(gen));
        crate::spine::set_current_conn(Some(conn.clone()));

        let transport = WsTransport::new(
            &config.host,
            config.port,
            &config.secret_key,
            config.use_tls,
            config.accept_invalid_certs,
            config.ca_cert_pem.clone(),
        );
        self.inner.cache.set_endpoint(&endpoint);
        let mut main_clear = Vec::new();
        if endpoint_changed {
            // A different main server may reuse the same session ids. Clear only
            // main-wire state; Roam peers are parallel connections and their live
            // turns, replay gates, stores, and caches must survive this change.
            let mut state = self.inner.state.lock();
            state.sessions.clear();
            retain_roam_map(&mut state.session_freshness);
            retain_roam_map(&mut state.session_cwds);
            retain_roam_map(&mut state.sync_stamps);
            retain_roam_set(&mut state.in_flight);
            retain_roam_set(&mut state.replaying);
            retain_roam_set(&mut state.replay_admission_hold);
            retain_roam_map(&mut state.opening);
            retain_roam_map(&mut state.backfill);
            retain_roam_map(&mut state.pending);
            retain_roam_map(&mut state.pending_cache_invalidation);
            retain_roam_set(&mut state.suppressing);
            retain_roam_set(&mut state.quiet_replays);
            retain_roam_map(&mut state.replay_seen);
            retain_roam_set(&mut state.incomplete);
            retain_roam_map(&mut state.active_runs);
            retain_roam_map(&mut state.unstreamed_runs);
            retain_roam_map(&mut state.ended_runs);
            retain_roam_map(&mut state.session_configs);
            state.session_config_known.retain(|key| key.starts_with(crate::session::ROAM_PREFIX));
            retain_roam_map(&mut state.session_models);
            retain_roam_map(&mut state.turn_runs);
            retain_roam_map(&mut state.turn_mark);
            retain_roam_map(&mut state.turn_ask);
            retain_roam_set(&mut state.touched_during_turn);
            retain_roam_map(&mut state.turn_review);
            retain_roam_map(&mut state.last_turn_review);
            retain_roam_map(&mut state.advisor_notes);
            retain_roam_set(&mut state.advisor_followup);
            retain_roam_map(&mut state.advisor_epoch);
            retain_roam_map(&mut state.advisor_review);
            retain_roam_map(&mut state.advisor_pending);
            retain_roam_map(&mut state.presence_probed_at);
            retain_roam_map(&mut state.session_modes);
            retain_roam_map(&mut state.message_counts);
            retain_peer_slots(&mut state.label_pending);

            // Hidden hosts are endpoint-owned too. Remove the main slots and
            // their hidden ids, while leaving peer slots and peer backoff intact.
            let main_hidden: HashSet<String> = state
                .summarizer_sessions
                .iter()
                .filter(|(slot, _)| slot.ends_with(':'))
                .map(|(_, (hidden, _, _))| hidden.clone())
                .collect();
            retain_peer_slots(&mut state.summarizer_sessions);
            retain_peer_slots(&mut state.summarizer_pins);
            retain_peer_slot_set(&mut state.summarizer_busy);
            state.summarizer_ids.retain(|id| !main_hidden.contains(id));
            state
                .summarizer_replies
                .retain(|id, _| !main_hidden.contains(id));
            state.hidden_backoff.retain(|purpose, _| {
                purpose != "tasks"
                    && purpose != "labels:"
                    && purpose != "advisor:"
                    && !purpose.starts_with("file:main:")
            });
            state.hidden_work.clear();
            for kind in ["advisor", "labels"] {
                let prefix = format!("{kind}:");
                let count = state
                    .summarizer_busy
                    .iter()
                    .filter(|slot| slot.starts_with(&prefix))
                    .count() as i32;
                if count > 0 {
                    state.hidden_work.insert(kind.to_string(), count);
                }
            }
            state.resync_ticks = 0;
            state.touch_gen += 1;
            drop(state);
            self.inner
                .hidden_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            main_clear = self.inner.hub.clear_main();
            self.inner.tasks_session.lock().take();
            // Hidden hosts are cheap to recreate and may have been minted by an
            // in-flight request on the old identity. Drop them all; the generation
            // guard below prevents that old request from publishing one back.
            self.inner.file_sessions.lock().clear();
            self.inner
                .tool_prefix
                .lock()
                .retain(|key, _| !key.starts_with(':'));
            self.inner.thread_map.lock().clear();
            self.inner.pending_project.lock().take();
            self.inner.last_notes.lock().clear();
            self.inner.issue_rows.lock().clear();
        }
        {
            let mut state = self.inner.state.lock();
            state.last_config = Some(config);
            state.user_disconnect = false;
            state.reconnect_gen += 1; // any connect supersedes pending timers
            if fresh {
                state.reconnect_attempts = 0;
            }
        }
        *self.inner.conn.lock() = Some(conn.clone());
        drop(_endpoint_guard);
        for (store, ops) in main_clear {
            store.emit_clear_ops(ops);
        }
        if seed_directory {
            // UI callbacks stay outside the endpoint-transition lock. Load only
            // this endpoint's directory; foreign cached rows remain unreadable.
            self.seed_cached_directory();
        }
        {
            let _endpoint_guard = self.inner.endpoint_lock.lock();
            let task_conn = conn.clone();
            let task = crate::roam::runtime().spawn(async move {
                let result = crate::spine::run_connection(task_conn.clone(), transport).await;
                task_conn.on_connection_ended(result);
            });
            *self.inner.conn_task.lock() = Some(task);
            self.inner
                .endpoint_transitioning
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        (conn, ready_rx)
    }

    /// Block (bounded) until the connection is ready or fails. The reconnect
    /// path runs inside the runtime and never blocks.
    pub(crate) fn wait_ready(&self, ready_rx: oneshot::Receiver<Result<(), String>>) {
        if tokio::runtime::Handle::try_current().is_ok() {
            return;
        }
        let rt = crate::roam::runtime();
        rt.block_on(async {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(15), ready_rx).await;
        });
    }

    pub(crate) fn on_conn_status_from(&self, gen: Option<u64>, status: ConnectionStatus) {
        if let Some(gen) = gen {
            let current = self.inner.state.lock().conn_gen == gen
                && !self
                    .inner
                    .endpoint_transitioning
                    .load(std::sync::atomic::Ordering::SeqCst);
            if !current {
                return; // a superseded wire cannot rewind the current state
            }
        }
        let mut state = self.inner.state.lock();
        if state.user_disconnect {
            drop(state);
            self.emit_status(ConnectionStatus::Disconnected);
            return;
        }
        state.status = status.clone();
        let lost = if matches!(status, ConnectionStatus::Ready) {
            state.reconnect_attempts = 0;
            state.reconnect_gen += 1;
            Vec::new()
        } else {
            // A main-wire drop kills ITS turns; a roam peer's turn is a
            // different connection and must survive this. Do NOT remove the
            // keys here: `turn_lost` is the one helper that ends a lost turn
            // everywhere (roam uses it too) — it releases `in_flight`, marks
            // the store incomplete, seals/saves it and emits `run_ended`.
            state
                .in_flight
                .iter()
                .filter(|key| !key.starts_with(crate::session::ROAM_PREFIX))
                .cloned()
                .collect()
        };
        drop(state);
        self.turns_lost(lost);
        if matches!(status, ConnectionStatus::Ready) {
            // A session/load replay just finished — fresh-cache opens, resume
            // after reconnect, and in-place resync all land here with the full
            // replayed transcript in the store. Persist it so the NEXT open
            // renders from cache (freshness matches) instead of replaying the
            // same delta again. on_prompt_done alone only covered the
            // prompt-turn case, which is why reopening a replayed session
            // re-streamed it every time.
            // An unowned store belongs to whatever session just bound: a fresh
            // session/new starts empty and its rows accumulate from here.
            // The session THIS wire bound (the display may belong to a peer).
            let bound = self
                .inner
                .conn
                .lock()
                .as_ref()
                .and_then(|conn| conn.active_session_id());
            let pending_project = self.inner.pending_project.lock().take();
            if let (Some(project), Some(session_id)) = (pending_project, bound.clone()) {
                self.record_project_assignment(session_id, Some(project));
            }
            // The handshake's bind arrived before this Ready. Announce it once
            // here; a failed load left nothing bound (and cleared its watch),
            // so the advisory Ready after grouse#19 cannot report an open.
            self.maybe_announce_open(bound.as_deref(), gen);
            if let Some(key) = bound {
                {
                    let mut state = self.inner.state.lock();
                    // The replay/new just completed, so the store is a faithful
                    // copy of the server's transcript — unless a turn is still
                    // in flight.
                    if state.in_flight.contains(&key) {
                        state.incomplete.insert(key.clone());
                    }
                    // A non-empty replay clears incomplete in replay_held.
                    // Preserve an existing flag here: an empty/ambiguous replay
                    // deliberately leaves it set so Ready cannot certify stale
                    // paint or save it with a freshness token.
                }
                self.save_cache_for(&key);
                // Record the server's current stamp from a session/info probe
                // (no cache write: a load's store is only current up to the
                // stamp its replay carried). This makes a later open compare
                // the cache against the server's real position.
                self.refresh_stamp(&key, false);
            }
            self.flush_pending();
            self.start_sync_poll();
            // A review whose reply was stranded by the dead wire can be resynced now.
            self.retry_pending_advisor_reviews();
            // A successful plain-ACP load has no session/info probe to refresh
            // the cache token. Relist once so the next cache save uses the
            // server's current list metadata rather than the pre-load count.
            let plain_relist = self
                .inner
                .conn
                .lock()
                .as_ref()
                .is_some_and(|conn| conn.take_plain_relist());
            if plain_relist {
                self.list_sessions();
            }
        }
        self.inner.listener.on_status(status);
    }

    /// End every turn in `keys` whose wire is gone. The roam path does exactly
    /// this in `RoamPeer::connection_ended`; the main wire and `roam_disconnect`
    /// used to drop their keys from `in_flight` by hand, leaving the client
    /// "working" forever with a composer full of queued prompts. Clearing
    /// `active_runs` here also stops a dead run id from re-arming the turn on a
    /// later touch; the empty run id frees busy/steer state on the client.
    pub(crate) fn turns_lost(&self, keys: impl IntoIterator<Item = String>) {
        let host = self.host();
        for key in keys {
            self.inner.state.lock().active_runs.remove(&key);
            self.inner
                .listener
                .on_active_run(key.clone(), String::new());
            crate::session::DispatchHost::turn_lost(&*host, &key);
        }
    }

    /// `session/info` probe for the active session: record its updatedAt (the
    /// cache-freshness comparison) and refresh the per-session resync baseline
    /// so our own just-completed change does not read as a remote one. Does not
    /// write the cache — see [`Self::refresh_stamp`].
    pub(crate) fn probe_stamp(&self) {
        if let Some(session_id) = self.active_session_id() {
            self.refresh_stamp(&session_id, false);
        }
    }

    /// Re-read a session's stamp from its OWNING connection. `persist` writes
    /// the store with the probed stamp — only safe when the store holds the
    /// turn that moved it (after our own prompt). Works for the main wire and
    /// a peer alike.
    pub(crate) fn refresh_stamp(&self, session_id: &str, persist: bool) {
        let Some(owner) = self.owner_for(session_id) else {
            return;
        };
        // A plain ACP endpoint has no `_goose/unstable/session/info`: skip the
        // probe entirely rather than sending a call the server will reject.
        if !owner.supports_goose() {
            return;
        }
        let params = json!({ "sessionId": owner.wire_id(session_id) });
        let core = self.clone();
        let key = session_id.to_string();
        crate::roam::runtime().spawn(async move {
            let reply =
                crate::session::request(owner.as_ref(), "_goose/unstable/session/info", params)
                    .await
                    .ok()
                    .and_then(|reply| reply.get("session").cloned());
            // The same probe carries the run (goose 1.62, `_meta.goose.activeRunId`).
            // A probe may START a run it finds — opening a chat whose turn is running on
            // another device must leave this client able to steer and stop it, and must not
            // send a prompt the server would reject with "session already has active run"
            // (grouse#62). It never ENDS one: a reply is a snapshot and can predate the
            // notification that reported the run we hold.
            if let Some(session) = reply.as_ref() {
                let declared = crate::session::dispatch::declared_run_in_info(session);
                core.adopt_probed_run(&key, declared);
            }
            let probed = reply.map(|session| {
                let updated_at = session
                    .get("updatedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let message_count = session
                    .pointer("/_meta/messageCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                (updated_at, message_count)
            });
            let remote_touched = {
                let state = core.inner.state.lock();
                state.touched_during_turn.contains(&key)
            };
            if let Some((updated_at, message_count)) = probed {
                let mut state = core.inner.state.lock();
                // The cache saved below is stamped with this: the count the
                // server holds after the turn (never the probe's `updatedAt`,
                // which the next open's own load moves — `session::freshness_token`).
                let token = crate::session::freshness_token(message_count);
                if !token.is_empty() {
                    state.session_freshness.insert(key.clone(), token);
                }
                if message_count >= 0 {
                    state.message_counts.insert(key.clone(), message_count);
                }
                // Baseline for the move test in `on_session_probe`. Without
                // this, the first `session_info_update` after a prompt (the
                // server's own run-end touch) probes "moved" and replays the
                // session we just finished streaming. A touch that arrived
                // DURING our turn is the exception: re-baselining here would
                // hide the remote rows forever (finish_turn re-arms the resync).
                if !remote_touched && !updated_at.is_empty() && message_count >= 0 {
                    state
                        .sync_stamps
                        .insert(key.clone(), (updated_at, message_count));
                }
            }
            // Stamping is all this save is for, so it never runs over an EMPTY
            // store: saving no rows deletes the file. `disconnect()` clears the
            // displayed store, and a probe still in flight then answered into it —
            // a chat opened and closed within one round trip lost its saved
            // transcript (found 2026-12-09 by the push prefetch, which does exactly
            // that on a slow link).
            if persist && !remote_touched && !core.store_for(&key).is_empty() {
                core.save_cache_for(&key);
            }
        });
    }

    /// A connection ended. Explicit disconnect → nothing more (status already
    /// surfaced as Disconnected). Superseded connection → inert. Every OTHER
    /// drop advances the backoff budget, including a wire established by
    /// `connect_attach` that bound nothing — those previously stayed offline
    /// forever because reconnect was gated on `active_session_id()`.
    ///
    /// The resume target is explicit and conservative: bind/display only the
    /// session the client is actually showing, and only if the main wire owns
    /// it. A roam chat on screen (`roam:` display id or an active peer label)
    /// means the main wire reconnects ATTACHED, never repainting the peer's
    /// chat with a stale main session (bind == display; grouse#58aaef0a).
    pub(crate) fn on_connection_ended(&self, gen: u64, _result: Result<(), String>) {
        let _endpoint_guard = self.inner.endpoint_lock.lock();
        // Release only opens owned by the connection that ended. A newer
        // connection may already have claimed the same session id.
        self.inner.state.lock().opening.retain(|key, (_, owner)| {
            key.starts_with(crate::session::ROAM_PREFIX) || *owner != gen
        });
        let resume = {
            let mut state = self.inner.state.lock();
            // Teardown from a superseded wire is inert. In particular, it must
            // not clear a Full-refresh claim armed by the newer generation.
            if state.conn_gen != gen {
                return;
            }
            // A failed main-wire setup must not leave a deferred Full-refresh
            // invalidation for a later, unrelated replay to consume.
            state
                .pending_cache_invalidation
                .retain(|key, _| key.starts_with(crate::session::ROAM_PREFIX));
            if state.user_disconnect {
                drop(state);
                crate::spine::set_current_conn(None);
                return;
            }
            let displayed = self.inner.hub.displayed_key();
            let bound = self
                .inner
                .conn
                .lock()
                .as_ref()
                .and_then(|conn| conn.active_session_id());
            let peer = self.inner.active_peer_label.read().clone();
            match (bound, displayed, peer) {
                (Some(session), Some(key), None)
                    if session == key && !session.starts_with(crate::session::ROAM_PREFIX) =>
                {
                    Some(session)
                }
                _ => None,
            }
        };
        drop(_endpoint_guard);
        crate::spine::set_current_conn(None);
        self.schedule_reconnect(resume);
    }

    /// Exponential backoff: 500ms·2^n capped at 15s, at most 6 attempts; reset
    /// on Ready (desktop maybeReconnect). Surfaced only via `on_status`.
    pub(crate) fn schedule_reconnect(&self, resume: Option<String>) {
        let mut state = self.inner.state.lock();
        if state.user_disconnect {
            return;
        }
        if state.reconnect_attempts >= 6 {
            drop(state);
            self.emit_status(ConnectionStatus::Error {
                message: "connection lost; giving up after 6 reconnect attempts".to_string(),
            });
            return;
        }
        let delay_ms = crate::spine::reconnect_delay_ms(state.reconnect_attempts);
        state.reconnect_gen += 1;
        let gen = state.reconnect_gen;
        drop(state);
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            core.on_reconnect_timer(gen, resume);
        });
    }

    pub(crate) fn on_reconnect_timer(&self, gen: u64, resume: Option<String>) {
        let mut state = self.inner.state.lock();
        if state.user_disconnect || state.reconnect_gen != gen {
            return;
        }
        state.reconnect_attempts += 1;
        let config = state.last_config.clone();
        drop(state);
        let Some(config) = config else { return };
        let Some(resume) = resume else {
            // No main-owned chat on screen: bring the wire back WITHOUT binding
            // one (a roam chat or a landing page is still displayed).
            let (_, _rx) = self.connect_with(
                config,
                ConnectSpec::Attach,
                false,
                false,
                false,
                CacheInvalidationClaim::default(),
            );
            return;
        };
        // The reader may have switched to a peer chat during the backoff. The
        // display gate is checked again here — resuming now would bind and
        // repaint a chat nobody is looking at.
        let still_displayed = {
            let displayed = self.inner.hub.displayed_key();
            let peer = self.inner.active_peer_label.read().clone();
            peer.is_none()
                && displayed.as_deref() == Some(resume.as_str())
                && !resume.starts_with(crate::session::ROAM_PREFIX)
        };
        if !still_displayed {
            let (_, _rx) = self.connect_with(
                config,
                ConnectSpec::Attach,
                false,
                false,
                false,
                CacheInvalidationClaim::default(),
            );
            return;
        }
        let cwd = self.resolve_cwd(&resume);
        // The freshness gate open_session applies: a session whose cached
        // transcript is up to date must not replay just because the socket
        // dropped (screen-off / background reconnects re-streamed the whole
        // convo every time). The store kept the live transcript across the
        // drop, so a fresh suppress keeps the UI exactly as it was; a stale one
        // replays (see below: the live rows are marked provisional and the
        // replay replaces them).
        let paint = self.plan_cache_paint(&resume, false);
        let suppress = paint.suppress;
        // The store holds the LIVE transcript across the drop, not a painted
        // cache, so there is no merge base: `replace_rich_for_merge` was never
        // called and the store's `merging` flag is off. A "merge" here would
        // therefore just APPEND the replay onto the live rows — and goose
        // re-assigns `tool_call_id`s from `call_0` on every replay, so appending
        // duplicates every replayed row and collides the ids (the
        // repeated/duplicated-bubble bug). Arm the provisional drop instead: the
        // first replayed row supersedes the live rows and the replay rebuilds
        // cleanly. Never arm a merge on reconnect — the paint it would need does
        // not exist.
        //
        // The replay that follows is bounded by what the store already holds
        // (`session::replay_held`: a tail never asks for less than the store's
        // rows), so a chat resumed with 60 rows on screen re-fetches ~140
        // messages instead of the whole conversation — and a store with the
        // whole conversation still gets the whole conversation back.
        if !suppress {
            self.store_for(&resume).mark_provisional();
        }
        let (_, _rx) = self.connect_with(
            config,
            ConnectSpec::Resume {
                session_id: resume,
                cwd,
            },
            suppress,
            false,
            false,
            CacheInvalidationClaim::default(),
        );
    }

    // -- hooks ----------------------------------------------------------------

    pub(crate) fn status_hook(&self, gen: u64) -> Arc<dyn Fn(ConnectionStatus) + Send + Sync> {
        let core = self.clone();
        Arc::new(move |status| core.on_conn_status_from(Some(gen), status))
    }

    pub(crate) fn config_hook(&self, gen: u64) -> Arc<dyn Fn(Option<Vec<ConfigOption>>) + Send + Sync> {
        let core = self.clone();
        Arc::new(move |options| {
            // Config belongs to the wire that answered the initialize handshake;
            // a late reply from a dead wire must not overwrite the new one's.
            let current = core.inner.state.lock().conn_gen == gen;
            if current {
                // Attribute the options to the main wire's bound chat: the
                // label summarizer follows that chat's model (session/new|load
                // replies arrive here; bind_session ran before emit_config).
                let key = core
                    .inner
                    .conn
                    .lock()
                    .as_ref()
                    .and_then(|conn| conn.active_session_id());
                if let Some(key) = key {
                    if let Some(options) = options {
                        core.apply_config(&key, options, true);
                    }
                }
            }
        })
    }

    pub(crate) fn ended_hook(&self, gen: u64) -> Arc<dyn Fn(Result<(), String>) + Send + Sync> {
        let core = self.clone();
        Arc::new(move |result| core.on_connection_ended(gen, result))
    }

    pub(crate) fn emit_status(&self, status: ConnectionStatus) {
        self.inner.state.lock().status = status.clone();
        self.inner.listener.on_status(status);
    }
}
