// SPDX-License-Identifier: AGPL-3.0-or-later

//! Peer session lifecycle: intents into the command loop, the browse-mode
//! list, load/create replay gates and open-success emission. Moved verbatim.

use super::*;

/// Releases a peer's open claim on every exit, including cancellation during
/// verification. The token check protects a newer claim for the same session.
struct OpenGuard {
    host: Arc<dyn crate::session::DispatchHost>,
    key: String,
    token: u64,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.host.end_open(&self.key, self.token);
        self.host.replay_cleanup(&self.key);
    }
}

impl RoamPeer {
    /// Claim the open/verification window before a peer paints or queues a load.
    /// Core callers may claim first; this method is idempotent for that same peer
    /// and session, while a different in-flight open still fails closed.
    pub(crate) fn claim_open(&self, session_id: &str) -> bool {
        let key = self.cache_key(session_id);
        if self.inner.lock().opening.contains_key(&key) {
            return true;
        }
        let Some(token) = self.host.begin_open(&key) else {
            return false;
        };
        let mut inner = self.inner.lock();
        if inner.opening.contains_key(&key) {
            drop(inner);
            self.host.end_open(&key, token);
            return true;
        }
        inner.opening.insert(key, token);
        true
    }

    pub(crate) fn release_open(&self, key: &str) {
        let token = self.inner.lock().opening.remove(key);
        if let Some(token) = token {
            self.host.end_open(key, token);
            // Match OpenGuard: releasing an early open failure must also make
            // prompts/config work parked during the claim eligible to run (or
            // be re-queued if the owner is no longer ready).
            self.host.replay_cleanup(key);
        }
    }

    pub(crate) fn clear_opening(&self) {
        let claims: Vec<(String, u64)> = self.inner.lock().opening.drain().collect();
        for (key, token) in claims {
            self.host.end_open(&key, token);
        }
    }

    /// Open a session on this peer: `session/load` with the given cwd (the
    /// cwd is authoritative — `session/load` silently rewrites `working_dir`
    /// when it differs). Fire-and-forget into the peer's command loop, like
    /// the desktop's `openRoamSession`. The raw id is derived by stripping the
    /// `roam:<label>:` prefix when the caller passed a prefixed id.
    ///
    /// The Ready gate also accepts Connecting: the supervised reconnect keeps
    /// the command channel alive, so a tap landing in the re-dial window is
    /// answered by the next live link instead of vanishing. A truly dead peer
    /// (Disconnected/Error after the supervisor gives up) must NOT accept
    /// them — nothing will ever drain the queue.
    pub fn open_session(&self, session_id: String, cwd: String) {
        self.open_session_with(session_id, cwd, false);
    }

    /// Open/reload a peer session. `force` ignores cache freshness and takes a
    /// full replay (the desktop's "reload from the start").
    pub fn open_session_with(&self, session_id: String, _cwd: String, force: bool) {
        let key = self.cache_key(&session_id);
        if !self.claim_open(&session_id) {
            return;
        }
        match self.status() {
            // Syncing is accepted for the same reason Connecting is: the command queue
            // lives on the PEER, so a command sent now is buffered and runs when the
            // loop picks it up. Dropping it silently meant a Reload press during a
            // resync (or a reconnect's sync) did nothing at all — no request, no
            // status, no error, on the peer only (the main wire has no such gate).
            ConnectionStatus::Ready
            | ConnectionStatus::Connecting
            | ConnectionStatus::Syncing => {}
            _ => {
                self.release_open(&key);
                return;
            }
        }
        // The wire id is raw; the display id carries this peer's namespace.
        let raw = self.strip_prefix(&session_id);
        // Only the peer's own session metadata is authoritative for a load.
        // `session/load` rewrites working_dir from the value sent, so a caller
        // supplied path (especially the main connection's) must never be used
        // as a fallback for an unknown session.
        let cwd = <Self as ChatEndpoint>::session_cwd(self, &session_id)
            .filter(|known| !known.is_empty());
        let Some(cwd) = cwd else {
            self.release_open(&key);
            self.listener.on_session_open_failed(
                session_id,
                "no known working directory for this Roam session".to_string(),
            );
            return;
        };
        if self
            .cmd_tx
            .send(PeerCommand::OpenSession {
                session_id: raw,
                cwd,
                force,
            })
            .is_err()
        {
            self.release_open(&key);
        }
    }

    /// Update the peer-owned cwd metadata after a successful working-dir rewrite.
    /// Hidden file hosts are invalidated by Core at the same time, so the next
    /// host is created in the new directory rather than reused at the old one.
    pub(crate) fn update_session_cwd(&self, display: &str, cwd: &str) {
        let raw = self.strip_prefix(display);
        self.inner
            .lock()
            .session_cwds
            .insert(raw, cwd.to_string());
    }

    /// Create a fresh session on this peer. The peer's goose has no default
    /// cwd, so one is required (like `session/new` on the main connection);
    /// the caller resolves it the same way `open_session` does. Fire-and-forget
    /// into the peer's command loop, like the desktop's `openRoamSession`.
    /// Same Ready-or-Connecting gate: queued commands ride the reconnect.
    pub fn new_session(&self, cwd: String) {
        self.new_session_in_mode(cwd, None);
    }

    /// The same, in a mode (`grouse.mode`: dev). The mode is a tag written on
    /// `session/new` — the peer's goose stores it and filters on it, so a roam chat
    /// can be a dev chat exactly like a local one.
    pub fn new_session_in_mode(&self, cwd: String, mode: Option<String>) {
        match self.status() {
            ConnectionStatus::Ready | ConnectionStatus::Connecting => {}
            _ => return,
        }
        let requested = cwd.trim().to_string();
        let cwd = if requested.is_empty() {
            // Normal New Chat actions use a cwd already known on THIS peer.
            // If there is none, refuse rather than borrowing Main's path or
            // inventing a remote directory.
            self.default_cwd().unwrap_or_default()
        } else {
            requested
        };
        if cwd.is_empty() {
            self.listener.on_status(ConnectionStatus::Alert {
                message: format!(
                    "roam peer '{}' has no known working directory; choose one explicitly for a new session",
                    self.label
                ),
            });
            return;
        }
        let _ = self.cmd_tx.send(PeerCommand::NewSession { cwd, mode });
    }

    /// Re-fetch this peer's session list (a client sidebar refresh, a session
    /// mutation such as rename/archive/delete, a resync). The remote goose does
    /// not reliably notify us of our own mutation, so the peer re-lists
    /// explicitly to keep its drawer accurate. Fire-and-forget into the command
    /// loop.
    ///
    /// Gated like `open_session`: a command is queued for a link that is up or
    /// coming up (the queue rides a reconnect), never for a peer that is closed
    /// or gave up — an unbounded queue would hold every later refresh for a
    /// peer that will never read it.
    pub fn relist(&self) {
        match self.status() {
            ConnectionStatus::Ready
            | ConnectionStatus::Connecting
            | ConnectionStatus::Syncing => {
                let _ = self.cmd_tx.send(PeerCommand::Relist);
            }
            _ => {}
        }
    }

    /// Disconnect the peer: FIN + cancel the stream (unblocks the reader),
    /// shut down the command loop, and report the terminal status.
    pub fn close(&self) {
        // Before tearing anything down: an explicit disconnect is an exit from
        // the open session just as much as a switch is.
        self.save_open_transcript();
        self.clear_opening();
        {
            let mut inner = self.inner.lock();
            if inner.closing {
                return;
            }
            inner.closing = true;
            inner.status = ConnectionStatus::Disconnected;
        }
        let _ = self.cmd_tx.send(PeerCommand::Close);
        if let Some(stream) = self.inner.lock().stream.clone() {
            stream.shutdown();
            stream.cancel();
        }
        self.emit_status("disconnected");
    }

    /// Persist the currently open session's transcript.
    ///
    /// Called on every exit from a session, not just a switch to another one.
    /// It used to run ONLY when `open` replaced a previous session, so a peer
    /// chat opened and then left by killing the app was never written at all —
    /// the cache only survived if you happened to open a second session on the
    /// same peer in the same run, which is why peer transcripts looked like they
    /// were not cached across restarts.
    pub fn save_open_transcript(&self) {
        let Some(open) = self.inner.lock().open_session_id.clone() else {
            return;
        };
        let key = self.cache_key(&open);
        // A store that is MID-REPLAY is a partial ingest (emissions held, rows
        // still arriving). Saving it here cached whatever prefix had landed, and
        // the next open then painted that prefix and planned a merge from it —
        // which is why repeated manual refreshes of one chat showed a different
        // "checkpoint" each time.
        if self.host.replaying(&key) {
            return;
        }
        // The core owns the freshness rule (a mid-turn store is written with an
        // empty stamp); duplicating it here would let a dropped peer turn look
        // current.
        self.host.cache_session(&key);
    }

    /// Send a raw JSON-RPC request over this peer's connection — the
    /// peer-side mirror of the spine's `Conn::rpc`. Synchronous: the request
    /// is spawned onto the core runtime and this call blocks on the reply.
    /// Chat/unstable intents route here while this peer owns the active
    /// session. Call from a UI/intent thread, not from inside the dispatch
    /// loop.
    pub fn rpc(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        crate::session::ensure_rpc_supported(method, self.supports_goose())?;
        let conn = { self.inner.lock().conn.clone() }
            .ok_or_else(|| AcpError::internal_error().data("roam peer not connected"))?;
        let msg = UntypedMessage::new(method, self.wire_params(params))?;
        let (tx, rx) = std_mpsc::channel();
        runtime().spawn(async move {
            let _ = tx.send(conn.send_request(msg).block_task().await);
        });
        // Control calls are bounded (S-RC-6); prompts never travel through
        // this path anymore (Core's one transmit path owns them).
        let limit =
            crate::session::rpc_timeout(method).unwrap_or(std::time::Duration::from_secs(30));
        match rx.recv_timeout(limit) {
            Ok(inner) => inner,
            Err(_) => Err(AcpError::internal_error().data("roam rpc timed out")),
        }
    }

    /// Preprocess outbound `sessionId` params at the peer wire boundary.
    ///
    /// The app and the spine always address this peer's sessions by their
    /// prefixed id (`roam:<label>:<raw>`, see `open_session`). The remote
    /// goose knows only the raw id — `open_session` strips the prefix for the
    /// same reason — so every request/notification that carries a
    /// `sessionId` must be stripped to the raw id before it leaves this peer's
    /// connection, or the remote cannot resolve the session. This is the
    /// single rewrite point for `rpc` and `notify`; a `sessionId` that does
    /// not carry *this* peer's exact prefix passes through untouched (a raw id
    /// is already correct, and another peer's prefix can't reach this
    /// connection because `route()` resolves by label).
    pub(crate) fn wire_params(&self, params: Value) -> Value {
        let Value::Object(mut object) = params else {
            return params;
        };
        let stripped = match object.get("sessionId") {
            Some(Value::String(id)) => self.strip_prefix(id),
            _ => return Value::Object(object),
        };
        if stripped == object["sessionId"].as_str().unwrap_or_default() {
            return Value::Object(object);
        }
        object.insert("sessionId".into(), Value::String(stripped));
        Value::Object(object)
    }

    /// Send a raw JSON-RPC notification over this peer's connection (e.g.
    /// `session/cancel`) — the peer-side mirror of the spine's `Conn::notify`.
    /// Fully synchronous and non-blocking: the notification is handed to the
    /// SDK's outgoing channel; there is no reply to wait for.
    pub fn notify(&self, method: &str, params: Value) -> Result<(), AcpError> {
        let conn = self
            .inner
            .lock()
            .conn
            .clone()
            .ok_or_else(|| AcpError::internal_error().data("roam peer not connected"))?;
        let msg = UntypedMessage::new(method, self.wire_params(params))?;
        conn.send_notification(msg)
    }

    /// Whether a reconnect resume of `raw` may re-open it: only while that
    /// session is the chat on screen.
    ///
    /// The display gate is global (`SessionHub::displayed`), so a load that
    /// claims the display for a session the reader is not looking at silences
    /// the chat they ARE looking at — every `on_item` for the visible session
    /// is gate-dropped. A resume of a background chat is not worth that: the
    /// session keeps its `open_session_id`, its cached rows stay on disk, and
    /// a fresh `open_session` reloads it when the reader comes back.
    pub(crate) fn resume_is_displayed(&self, raw: &str) -> bool {
        let key = self.cache_key(raw);
        self.hub.displayed_key().as_deref() == Some(key.as_str())
    }

    /// The reconnect resume owed from `connection_ended`, run once the fresh
    /// link's handshake has listed sessions.
    ///
    /// `resume_pending` is consumed BEFORE the decision so a session that
    /// can't be re-opened (or is no longer on screen) can't wedge every later
    /// reconnect. It is the peer mirror of the main connection's conservative
    /// rule (`on_connection_ended`: resume only when `bound == displayed`):
    /// re-open the session that was live when the link died ONLY if it is
    /// still the displayed chat. The peer's `open_session_id` is merely "the
    /// session last opened on THIS peer" — the reader can have switched to a
    /// main chat (or another peer) while the link was down, and resuming then
    /// used to call `hub.display` unconditionally and steal the gate: a
    /// container chat's echo, CoT, tools and reply all vanished after a
    /// Phaethon reconnect until a reload re-displayed it (2026-12-25, gh#111
    /// family: TRACE `display 20261225_14 -> roam:Phaethon:20261114_9`, then
    /// `gate drop key=20261225_14 Upsert @11`).
    pub(crate) async fn resume_owed(&self) {
        let resume = self.inner.lock().resume_pending.take();
        let Some(raw) = resume else { return };
        if !self.resume_is_displayed(&raw) {
            return;
        }
        let cwd = self
            .inner
            .lock()
            .session_cwds
            .get(&raw)
            .cloned()
            .unwrap_or_default();
        if let Err(error) = self.load_session(raw, cwd, false).await {
            self.command_failed(format!("roam resume: {error}"));
        }
    }

    /// `session/load` a (raw) session id on this live connection and make it
    /// the open chat. A stale/archived session can't be resumed — fall back
    /// to a fresh session rather than leaving the chat wedged on the failed
    /// load (desktop `response()` behavior). Used by the user's tap (the
    /// OpenSession command), a forced reload, and a reconnect resume whose
    /// session is still the displayed chat (`resume_owed`).
    ///
    /// Untyped sends: the raw reply `Value` is needed both to surface the
    /// peer's own {provider, model, effort} config (the app's model picker
    /// for this peer comes from here, not from the main connection) and to
    /// derive the new session id on the fallback path. mcpServers is REQUIRED
    /// by the remote deserializer (same strictness as session/new — missing
    /// field = hard error).
    /// The `Result` carries only the JSON-RPC envelope construction; every
    /// wire-level load failure is handled (or surfaced) internally.
    pub(crate) async fn load_session(
        &self,
        raw: String,
        cwd: String,
        force: bool,
    ) -> Result<(), AcpError> {
        let key = self.cache_key(&raw);
        // Take ownership of the queued open claim, or claim a reconnect resume
        // directly. The guard releases it on every early return/cancellation;
        // `end_replay` may already have released it successfully.
        let queued_token = self.inner.lock().opening.remove(&key);
        let token = match queued_token {
            Some(token) => token,
            None => match self.host.begin_open(&key) {
                Some(token) => token,
                None => {
                    return Err(AcpError::internal_error().data(
                        "another open owns this Roam session",
                    ));
                }
            },
        };
        let _open_guard = OpenGuard {
            host: self.host.clone(),
            key: key.clone(),
            token,
        };
        if cwd.is_empty() {
            let message = "a Roam session/load requires a known absolute working directory";
            if self.hub.is_displayed(&key) {
                self.listener.on_session_open_failed(
                    format!("roam:{}:{}", self.label, raw),
                    format!("session/load failed: {message}"),
                );
            }
            return Err(AcpError::invalid_params().data(message));
        }
        // Paint the cache and make this session the displayed one BEFORE the
        // load: replay chunks may arrive ahead of the reply, and they must land
        // in the store the UI is watching. This is the same paint policy the
        // main connection applies (one implementation, `session::plan_paint`).
        self.save_open_transcript();
        // A TURN IN FLIGHT makes the peer's copy incomplete by construction: goose
        // persists a message when it finishes, so no replay can contain the reply
        // being streamed — and a replay that replaces the store deletes it (and
        // clears the stream id, so the rest of the reply restarts mid-sentence).
        // The store we are already writing into is the newest copy; paint it and
        // bind only.
        let live_turn = self.host.turn_in_flight(&key);
        let listed = if live_turn {
            String::new()
        } else {
            let list = self.inner.lock().sessions.clone();
            freshness_stamp(self.host.as_ref(), &list, &key, self.supports_goose())
        };
        {
            let mut inner = self.inner.lock();
            inner.open_session_id = Some(raw.clone());
            // This is a session that already exists on the peer, so its mode is the
            // walk's business, not a mode this client wrote.
            inner.open_session_mode = None;
            // It is (or was) in the server's list: if a later relist drops it,
            // that is an archive/delete, not an empty chat to union back in.
            inner.open_session_listed = inner.sessions.iter().any(|s| s.id == key);
            if !cwd.is_empty() {
                // Remember the resolved cwd for the hidden summarizer session.
                inner.session_cwds.insert(raw.clone(), cwd.clone());
            }
        }
        // Only the chat on screen may take the display gate. Every user-intent
        // path (a tap via `Core::open_on_peer`, a reload via `refresh_session`)
        // calls `hub.display` synchronously BEFORE queueing this load, so the key
        // is already displayed here; if it is not, the reader switched away
        // after the command was queued (roam link down, tap queued, then a
        // container chat opened). The load still runs — into the session's own
        // store, where the gate keeps it silent and the green dot records the
        // new content — but the display and every open announcement stay with
        // the chat on screen (gh#138: claiming the gate for an off-screen
        // session gate-drops the visible chat's rows until a reload).
        let claim_display = self.hub.is_displayed(&key);
        let store = if claim_display {
            self.hub.display(&key)
        } else {
            self.hub.store(&key)
        };
        if live_turn {
            // The client cleared its rows when it asked for this session, so the
            // store has to be painted back to it. Then bind LOCALLY, with no
            // wire `session/load`: the link streaming this turn is already
            // attached to the session, and a load would replay rows the store
            // already holds — and, while it answered, suppress the LIVE chunks
            // arriving for it (gh#111: a chat reopened mid-turn lost the CoT,
            // tool rows and reply tail streamed in that window). The main
            // wire's live-turn open binds locally the same way.
            if claim_display {
                store.repaint_window();
                let config = self.host.session_config(&key);
                if !config.is_empty() {
                    self.host.config(&key, config, false);
                }
                self.report_session_opened(&key);
            }
            self.emit_status("ready");
            return Ok(());
        }
        let cache_claim = if force && !live_turn {
            // Arm only after cwd validation and the live-turn exception. The
            // shared replay lifecycle consumes this on success or failure.
            self.host.arm_cache_invalidation(&key)
        } else {
            Default::default()
        };
        let incomplete = self.host.is_incomplete(&key);
        let plan = crate::session::plan_paint(&self.cache, &key, &listed, force, incomplete);
        // Paint AND replay through the SHARED lifecycle (`session::load_with_plan`):
        // it claims the session's load slot for both halves, so a resync (spawned
        // onto the runtime, not the peer's command loop) can never append its rows
        // beside this one's mid-flight replay — the interleaving that put the first
        // turn's tool runs at the bottom of a reopened chat. It also ingests
        // silently and paints once, and discards the tail a current cache does not
        // need. This file used to hand-write the lifecycle and lost steps (no held
        // emissions, no `end_merge`), which is what made a reopened chat show its
        // recent prompts twice, the copy at the bottom.
        let reply = crate::session::load_with_plan_claim(
            self,
            self.host.as_ref(),
            &store,
            &key,
            &cwd,
            &plan,
            cache_claim.clone(),
        )
        .await;
        match reply {
            Ok(reply) => {
                self.emit_status("ready");
                self.emit_config(&reply, &key);
                // Re-baseline from the server after the replay, like the main
                // wire does (spine's post-load `stamp_probe`). Without it a peer
                // chat's cache keeps the stamp it had BEFORE the replay, so the
                // next open cannot tell that the rows it just fetched are current
                // — the second half of "it reloads every time".
                self.host.stamp_probe(&key, true);
                // Bind complete: one shared open-success event, under the
                // prefixed id the UI routes by. The reconnect resume goes
                // through this same function, so it notifies too.
                if claim_display {
                    self.report_session_opened(&key);
                }
            }
            Err(error) => {
                // If replay did not reach its guard, abandon only the claim this
                // open owned. A newer open's claim is a different value and stays.
                self.host
                    .cache_invalidation_claim(&key, false, cache_claim.clone());
                // The tapped session is stale/archived — do NOT quietly proxy
                // it with a fresh session on the peer: the user asked for THIS
                // session, and a blank replacement is the defect (grouse#19).
                // Keep the painted cache and report against the prefixed id —
                // but only when the chat is on screen; a background load that
                // failed must not surface an error over another chat.
                {
                    let mut inner = self.inner.lock();
                    inner.open_session_id = None;
                    inner.open_session_mode = None;
                    inner.open_session_listed = false;
                }
                if claim_display {
                    self.listener.on_session_open_failed(
                        format!("roam:{}:{}", self.label, raw),
                        format!("session/load failed: {error}"),
                    );
                }
            }
        }
        Ok(())
    }

    /// `session/new` on this peer: untyped so the reply `Value` surfaces the
    /// peer's own {provider, model, effort} config and the fresh session id
    /// (the app's model picker for this peer comes from `emit_config`). Opens
    /// the created session and reports ready.
    pub(crate) async fn create_session(
        &self,
        cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
        cwd: &str,
        mode: Option<&str>,
        notify_new: bool,
    ) -> Result<(), AcpError> {
        if cwd.is_empty() {
            return Err(AcpError::invalid_params()
                .data("a Roam session/new requires a known absolute working directory"));
        }
        // The remote goose's session/new deserializer REQUIRES mcpServers
        // (a missing field is a hard protocol error, not a default) — the
        // shared builder sends it for every transport.
        // Goose identity is not tag proof. Write a mode only after this
        // connection's read-only probe proved filtered tag support; otherwise
        // create the ordinary legacy session and leave its mode unknown.
        let tags_supported = self.supports_tags();
        let features = self.features();
        let params = crate::session::session_new_params(
            "grouse",
            cwd,
            None,
            None,
            mode,
            crate::session::SessionNewGates::new(
                features,
                self.supports_goose(),
                tags_supported,
            ),
        );
        let requested_mode = mode
            .map(str::trim)
            .filter(|value| crate::session::MODE_VALUES.contains(value));
        let open_mode = if features && tags_supported && requested_mode.is_some() {
            requested_mode.map(str::to_string)
        } else if features && tags_supported && mode.is_none() {
            Some(crate::session::DEFAULT_MODE.to_string())
        } else {
            Some(crate::session::UNKNOWN_MODE.to_string())
        };
        let reply = cx
            .send_request(UntypedMessage::new("session/new", params)?)
            .block_task()
            .await
            .map_err(|error| {
                AcpError::internal_error().data(format!("roam session/new: {error}"))
            })?;
        let sid = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.save_open_transcript();
        let key = format!("roam:{}:{sid}", self.label);
        {
            let mut inner = self.inner.lock();
            inner.open_session_id = Some(sid.clone());
            // What this creation actually proved. The synthetic row reads this
            // because a chat with no messages is in neither the peer's list nor
            // the mode walk; an unproven mode stays unknown.
            inner.open_session_mode = open_mode;
            // A just-created chat is EMPTY: goose will not list it until its
            // first message, so it lives only in the synthetic row for now.
            inner.open_session_listed = false;
            // The hidden summarizer needs this session's own cwd on the peer.
            inner.session_cwds.insert(sid.clone(), cwd.to_string());
        }
        self.hub.display(&key).clear();
        self.emit_status("ready");
        self.emit_config(&reply, &key);
        // The app opens a freshly created chat on this id — but ONLY when the
        // user initiated the create. The load-fallback create must not yank
        // the UI to a proxy session the user didn't ask for.
        if notify_new {
            self.listener.on_peer_new_session(self.label.clone(), sid);
        }
        // The new chat is bound (hub.display + clear above): report the same
        // open-success event a peer load reports, after the app has been told
        // which id to switch to.
        self.report_session_opened(&key);
        // The created session must enter the peer's list or the app's drawer
        // never learns it exists (and cannot route a chat to it). Re-list.
        if self
            .server_capabilities()
            .is_some_and(|caps| caps.session_list)
        {
            let relist = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                list_all_peer_sessions(cx, &[], self.supports_goose()),
            )
            .await;
            if let Ok(Ok(list)) = relist {
                // The new chat is empty, so the mode walk cannot see it yet —
                // `open_session_mode` (set below) is what the synthetic row reads.
                let mut capabilities = self.server_capabilities().unwrap_or_default();
                let (modes, modes_complete, tags_supported) =
                    if capabilities.supports_goose() && !list.sessions.is_empty() {
                        let supported = probe_peer_tag_support(self, cx, &list).await;
                        capabilities = self.server_capabilities().unwrap_or(capabilities);
                        if supported {
                            let (modes, complete) = peer_session_modes(cx, true, true).await;
                            (modes, complete, true)
                        } else {
                            (HashMap::new(), false, false)
                        }
                    } else {
                        (
                            HashMap::new(),
                            false,
                            capabilities.supports_goose() && capabilities.supports_tags(),
                        )
                    };
                self.inner.lock().server_capabilities = Some(capabilities);
                let project_claims = crate::roam::peer_project_claims(self, &list).await;
                self.apply_sessions_with_modes_and_projects(
                    &list,
                    &modes,
                    tags_supported,
                    modes_complete,
                    &project_claims,
                );
            }
        }
        Ok(())
    }

    /// Surface the session config from a `session/load`|`session/new` reply as
    /// a `CoreListener::on_config` event. The remote goose populates the
    /// `model` option's `options` list with its featured models, so this is
    /// where a peer's model picker gets its choices. A reply without
    /// `configOptions` yields an empty vec — the app tolerates that.
    pub(crate) fn emit_config(&self, reply: &Value, key: &str) {
        if let Some(options) = crate::session::parse_config_options_present(reply) {
            // session/new|load is authoritative, including an explicit empty
            // list. The host still gates painting on this session being shown.
            self.host.config(key, options, true);
        }
    }

    /// Fold a fresh `session/list`'s cwds into what we already know, instead
    /// of replacing it: goose omits empty and hidden sessions, so a replace
    /// drops the cwd of the chat just created on this peer and every later
    /// `session/load` sends `""` (which goose treats as permission to rewrite
    /// `working_dir`). A changed cwd from the server wins; an absent one is
    /// left alone. Only a pathological map is pruned, oldest-looking
    /// non-listed keys first (HashMap has no order, so any stale key will do),
    /// and the open session's key is never dropped.
    pub(crate) fn merge_session_cwds(
        stored: &mut HashMap<String, String>,
        fresh: HashMap<String, String>,
        open: Option<&str>,
    ) {
        for (id, cwd) in &fresh {
            // A row with no cwd is not authority to forget one we already
            // learned (the remote can omit it on some list shapes).
            if cwd.is_empty() && stored.get(id).is_some_and(|old| !old.is_empty()) {
                continue;
            }
            stored.insert(id.clone(), cwd.clone());
        }
        if stored.len() <= Self::MAX_SESSION_CWDS {
            return;
        }
        let mut stale: Vec<String> = stored
            .keys()
            .filter(|id| !fresh.contains_key(id.as_str()) && Some(id.as_str()) != open)
            .cloned()
            .collect();
        for id in stale.drain(..) {
            stored.remove(&id);
            if stored.len() <= Self::MAX_SESSION_CWDS {
                return;
            }
        }
        // The fresh list itself can exceed the cap; drop arbitrary non-open
        // entries rather than growing the map without bound.
        while stored.len() > Self::MAX_SESSION_CWDS {
            let victim = stored
                .keys()
                .find(|id| Some(id.as_str()) != open)
                .cloned();
            match victim {
                Some(id) => {
                    stored.remove(&id);
                }
                None => break,
            }
        }
    }

    /// `session/list` arrived: store it, flip to Ready, emit. Browse mode — no
    /// session is auto-opened here (open only via `open_session`).
    ///
    /// [`Self::apply_sessions_with_modes`] for the paths that have not walked modes —
    /// the tests, and any caller with nothing to say about them.
    #[cfg(test)]
    pub(crate) fn apply_sessions(&self, list: &ListSessionsResponse) {
        self.apply_sessions_with_modes(list, &HashMap::new(), false, false);
    }

    /// [`Self::apply_sessions`] plus the per-mode walk's answer: raw session id ->
    /// mode, for the sessions that are NOT plain chats. `modes_complete` is true
    /// only when every non-default filtered walk succeeded; otherwise unclaimed
    /// rows remain unknown instead of being relabelled chat.
    #[cfg(test)]
    pub(crate) fn apply_sessions_with_modes(
        &self,
        list: &ListSessionsResponse,
        modes: &HashMap<String, String>,
        tags_supported: bool,
        modes_complete: bool,
    ) {
        self.apply_sessions_with_modes_and_projects(
            list,
            modes,
            tags_supported,
            modes_complete,
            &HashMap::new(),
        );
    }

    pub(crate) fn apply_sessions_with_modes_and_projects(
        &self,
        list: &ListSessionsResponse,
        modes: &HashMap<String, String>,
        tags_supported: bool,
        modes_complete: bool,
        project_claims: &HashMap<String, String>,
    ) {
        let goose = self
            .inner
            .lock()
            .server_capabilities
            .as_ref()
            .map(|caps| caps.supports_goose())
            .unwrap_or(false);
        let mut fresh_cwds = HashMap::new();
        let mut sessions: Vec<SessionSummary> = list
            .sessions
            .iter()
            .filter_map(|s| {
                let id = s.session_id.to_string();
                fresh_cwds.insert(id.clone(), crate::session::info_cwd(s));
                let mut summary =
                    crate::session::summary_from_info_for_endpoint(Some(&self.label), s, goose)?;
                summary.has_new = self.hub.has_new(&summary.id);
                // A row's own tag wins. Otherwise use a filtered claim, and use
                // the default only when the complete walk proves the complement.
                if summary.mode.is_none() {
                    summary.mode = Some(
                        modes.get(&id).cloned().unwrap_or_else(|| {
                            if tags_supported && modes_complete {
                                crate::session::DEFAULT_MODE.to_string()
                            } else {
                                crate::session::UNKNOWN_MODE.to_string()
                            }
                        }),
                    );
                }
                Some(summary)
            })
            .collect();
        let display_claims: HashMap<String, String> = project_claims
            .iter()
            .map(|(raw, project)| {
                let display = if raw.starts_with(&format!("roam:{}:", self.label)) {
                    raw.clone()
                } else {
                    format!("roam:{}:{raw}", self.label)
                };
                (display, project.clone())
            })
            .collect();
        crate::session::apply_project_claims(&mut sessions, &display_claims);
        {
            let mut inner = self.inner.lock();
            // A session the server USED to list but no longer does was
            // archived/deleted (lib.rs re-lists after those mutations). Without
            // this check the synthetic union below resurrects it as a ghost
            // row, and a later link drop queues it as `resume_pending` and
            // re-opens a chat the user deleted. An empty chat that was never
            // listed is NOT deleted — it has just not posted a message yet.
            if let Some(raw) = inner.open_session_id.clone() {
                let still_listed = list
                    .sessions
                    .iter()
                    .any(|s| s.session_id.to_string() == raw);
                if inner.open_session_listed && !still_listed {
                    inner.open_session_id = None;
                    inner.open_session_mode = None;
                    inner.open_session_listed = false;
                    inner.resume_pending = None;
                } else {
                    inner.open_session_listed = still_listed;
                }
            }
            // The peer's list only contains sessions that HAVE messages (goose's
            // session/list filters empty ones). A chat this client just created is
            // open but empty — invisible to the relist. Union it in: once its first
            // message lands, the server's own entry appears and the next list
            // replaces this synthetic row with server truth.
            if let Some(raw) = inner.open_session_id.clone() {
                let app_id = format!("roam:{}:{}", self.label, raw);
                if !sessions.iter().any(|s| s.id == app_id) {
                    let count = self.hub.store(&app_id).rich_transcript().len();
                    sessions.insert(
                        0,
                        SessionSummary {
                            // Local knowledge: this client created the session, so it
                            // knows the mode the tag was written with. An empty chat is
                            // in neither the peer's list nor the per-mode walk.
                            mode: inner.open_session_mode.clone(),
                            id: app_id,
                            title: String::new(),
                            updated_at: String::new(),
                            last_message_snippet: None,
                            project_id: None,
                            message_count: count as i64,
                            model: String::new(),
                            has_recipe: false,
                            has_new: false,
                            archived: false,
                            cached: false,
                        },
                    );
                }
            }
            // The cache-freshness baseline lives in the core, shared with the
            // main list. A peer's own list is the only place these counts
            // arrive, so publish them without emitting a touch event.
            for summary in &sessions {
                let token = crate::session::freshness_token_for_session(
                    summary.message_count,
                    &summary.updated_at,
                    goose,
                );
                self.host.record_freshness(&summary.id, &token);
                // The mode too: a peer chat's turn ends like any other, and the
                // advisor decides whether to review it from this.
                if let Some(mode) = &summary.mode {
                    self.host.session_mode(&summary.id, mode);
                }
            }
            inner.sessions = sessions;
            let open_key = inner.open_session_id.clone();
            Self::merge_session_cwds(
                &mut inner.session_cwds,
                fresh_cwds,
                open_key.as_deref(),
            );
            inner.status = ConnectionStatus::Ready;
            // The supervisor's outage posture keys on this: a link that has
            // been live earns the long budget and a fresh one per outage.
            inner.ever_ready = true;
        }
        self.emit_sessions(self.sessions());
        self.emit_status("ready");
        // Peer prompts queued while the link was down now have a wire.
        self.host.endpoint_ready(Some(&self.label));
    }

}
