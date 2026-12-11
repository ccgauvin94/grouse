// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hidden side channels: My Day/file host sessions, file ingest, advisor and label summarizers.
//! The facade, records and shared state stay in `lib.rs`; this module
//! contributes inherent `impl Core` methods only. Behaviour is unchanged.

use super::*;

impl Core {
    // -- My Day plumbing (`tasks.rs` holds the pure half) --------------------

    /// The hidden session the task calls run on, created on first use.
    ///
    /// Hidden so it never enters a session list, and `auto` because goose
    /// refuses app tool calls in every other mode. Nothing is ever prompted on
    /// it — it exists to host deterministic tool calls, so its context stays
    /// empty — which is why trading its mode away costs nothing.
    /// The hidden session a file fetch runs on for `owner`'s endpoint.
    ///
    /// Built exactly like the My Day task session (`_meta.hidden` + mode auto),
    /// because goose refuses a client-initiated `tools/call` on any session whose
    /// mode is not auto — with a message that reads like a permissions problem
    /// ("app tool calls require auto mode"). A download is not part of the
    /// conversation, so it must not borrow the conversation's mode.
    pub(crate) async fn file_wire(&self, owner: &Arc<dyn crate::session::ChatEndpoint>) -> Result<String, String> {
        let key = owner.label().unwrap_or_default();
        if let Some(wire) = self.inner.file_sessions.lock().get(&key).cloned() {
            return Ok(wire);
        }
        let purpose = format!("file:{key}");
        if !self.hidden_ready(&purpose) {
            return Err("the file host session failed moments ago; retrying shortly".to_string());
        }
        let cwd = self
            .inner
            .state
            .lock()
            .last_config
            .clone()
            .map(|c| c.cwd)
            .unwrap_or_default();
        let reply = match crate::session::request(
            owner.as_ref(),
            "session/new",
            crate::tasks::new_session_params(&cwd),
        )
        .await
        {
            Ok(reply) => reply,
            Err(error) => {
                self.hidden_failed(&purpose);
                return Err(error.to_string());
            }
        };
        let Some(wire) = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            self.hidden_failed(&purpose);
            return Err("session/new returned no session id".to_string());
        };
        if let Err(error) = crate::session::request(
            owner.as_ref(),
            "session/set_mode",
            crate::tasks::set_mode_params(&wire, "auto"),
        )
        .await
        {
            self.hidden_failed(&purpose);
            return Err(error.to_string());
        }
        self.inner
            .file_sessions
            .lock()
            .insert(key, wire.clone());
        self.hidden_created(&purpose);
        Ok(wire)
    }

    /// May a hidden session be created for `purpose` right now? See
    /// `CoreState::hidden_backoff`: after a failure, wait before minting another
    /// agent, and say so in the turn log so a burst is visible rather than
    /// inferred from a process count.
    pub(crate) fn hidden_ready(&self, purpose: &str) -> bool {
        let mut state = self.inner.state.lock();
        match state.hidden_backoff.get(purpose).copied() {
            Some(at) if at.elapsed() < HIDDEN_RETRY_AFTER => false,
            Some(_) => {
                state.hidden_backoff.remove(purpose);
                true
            }
            None => true,
        }
    }

    /// Record that a hidden session for `purpose` failed, so the next attempt
    /// waits instead of spawning another agent immediately.
    pub(crate) fn hidden_failed(&self, purpose: &str) {
        self.inner.state.lock().hidden_backoff.insert(
            purpose.to_string(),
            std::time::Instant::now(),
        );
        self.note(format!("hidden-session {purpose} failed; backing off"));
    }

    /// One line per creation, so "why are there N agents" is answerable from the
    /// turn log instead of a process count.
    pub(crate) fn hidden_created(&self, purpose: &str) {
        self.note(format!("hidden-session {purpose} created"));
    }

    pub(crate) async fn tasks_wire(&self) -> Result<(Arc<crate::spine::Conn>, String), String> {
        let conn = self
            .inner
            .conn
            .lock()
            .clone()
            .ok_or_else(|| "not connected".to_string())?;
        if let Some(wire) = self.inner.tasks_session.lock().clone() {
            return Ok((conn, wire));
        }
        if !self.hidden_ready("tasks") {
            return Err("the task host session failed moments ago; retrying shortly".to_string());
        }
        let cwd = self
            .inner
            .state
            .lock()
            .last_config
            .clone()
            .map(|c| c.cwd)
            .unwrap_or_default();
        let reply = match crate::session::request(
            conn.as_ref(),
            "session/new",
            crate::tasks::new_session_params(&cwd),
        )
        .await
        {
            Ok(reply) => reply,
            Err(error) => {
                self.hidden_failed("tasks");
                return Err(error.to_string());
            }
        };
        let Some(wire) = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            self.hidden_failed("tasks");
            return Err("session/new returned no session id".to_string());
        };
        // Not fatal: the tool call that follows reports the real failure, and
        // this alert is the only place that failure's CAUSE is named.
        if let Err(e) = crate::session::request(
            conn.as_ref(),
            "session/set_mode",
            crate::tasks::set_mode_params(&wire, "auto"),
        )
        .await
        {
            self.alert(format!("My Day: task session could not be set to auto ({e})"));
        }
        *self.inner.tasks_session.lock() = Some(wire.clone());
        self.hidden_created("tasks");
        Ok((conn, wire))
    }

    // -- File ingest plumbing (`attachments.rs` holds the pure half) --------

    /// One deterministic attachments tool call on `owner`'s hidden `auto`
    /// session. Uploads and downloads share this seam: a roam chat's bytes live
    /// on its peer, so the call must never fall back to the main wire.
    pub(crate) async fn attachment_call<F: Fn(&str) -> Value>(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        build: F,
    ) -> Result<Value, String> {
        let drop_wire = || {
            self.inner
                .file_sessions
                .lock()
                .remove(&owner.label().unwrap_or_default());
        };
        let wire = match self.file_wire(owner).await {
            Ok(wire) => wire,
            Err(e) => {
                drop_wire();
                return Err(e);
            }
        };
        let reply =
            self.call_grouse_tool(owner.as_ref(), build(&wire))
                .await;
        match reply {
            Ok(reply) => {
                if crate::tasks::is_error(&reply) {
                    drop_wire();
                    Err(crate::tasks::content_text(&reply))
                } else {
                    Ok(reply)
                }
            }
            Err(e) => {
                drop_wire();
                Err(e.to_string())
            }
        }
    }

    /// Pull one file: windows until `total`, then land it atomically.
    ///
    /// The owner is the chat's OWN endpoint, not the main wire: a file shared in
    /// a roam chat lives on that peer's filesystem, and `attachments__attachment_read`
    /// has to run there.
    pub(crate) async fn download_one(
        &self,
        display: &str,
        path: &str,
        name: &str,
        sha256: &str,
    ) -> Result<(PathBuf, u64), String> {
        let local = self.local_file_path(display, path, name, sha256);
        if !path_within_files(self.inner.cache.dir(), &local) {
            return Err("refusing a file path outside the cache".to_string());
        }
        // A finished copy is the whole answer: the name is content-addressed, so
        // an existing file IS this file -- but only if its bytes still hash to
        // the digest that named it.
        if let Ok(meta) = std::fs::symlink_metadata(&local) {
            if meta.file_type().is_symlink() {
                return Err("refusing a cached symlink".to_string());
            }
            if meta.len() > 0 {
                verify_cached_digest(&local, sha256)?;
                return Ok((local, meta.len()));
            }
        }
        let owner = self
            .owner_for(display)
            .ok_or_else(|| "no connection for that chat".to_string())?;
        // Deterministic calls run on the endpoint's hidden session, not the chat's
        // (see `file_wire`): the chat may be in approve mode, which refuses them.
        let wire = match self.file_wire(&owner).await {
            Ok(wire) => wire,
            Err(e) => {
                self.inner
                    .file_sessions
                    .lock()
                    .remove(&owner.label().unwrap_or_default());
                return Err(e);
            }
        };
        let mut data: Vec<u8> = Vec::new();
        loop {
            let params = crate::attachments::read_params(
                &wire,
                path,
                data.len() as u64,
                crate::attachments::DOWNLOAD_CHUNK,
            );
            // The shared 30 s control-call policy: a peer that stalls after one
            // chunk must fail (and emit FileEvent::Failed) instead of parking
            // this task forever.
            let reply =
                self.call_grouse_tool(owner.as_ref(), params)
                    .await
                    .map_err(|e| e.to_string())?;
            if crate::tasks::is_error(&reply) {
                // The hidden session is the usual casualty of a server restart or
                // an evicted session: drop it so the next tap rebuilds it.
                self.inner
                    .file_sessions
                    .lock()
                    .remove(&owner.label().unwrap_or_default());
                return Err(crate::tasks::content_text(&reply));
            }
            let payload = tool_json_payload(&reply)
                .ok_or_else(|| "the server returned no chunk".to_string())?;
            let chunk = crate::attachments::parse_read(&payload)?;
            // Appending by offset: a window out of place would silently reorder
            // the file, so refuse instead of assembling garbage.
            if chunk.offset != data.len() as u64 {
                return Err(format!(
                    "chunk arrived at offset {} while {} bytes were held",
                    chunk.offset,
                    data.len()
                ));
            }
            data.extend_from_slice(&chunk.data);
            if data.len() as u64 > crate::attachments::MAX_BYTES {
                return Err(format!(
                    "file exceeds the {} byte limit",
                    crate::attachments::MAX_BYTES
                ));
            }
            self.inner
                .listener
                .on_file(crate::attachments::FileEvent::Progress {
                    path: path.to_string(),
                    name: name.to_string(),
                    received: data.len() as u64,
                    total: chunk.total,
                    // Same DISPLAY id as Saved/Failed for this one fetch.
                    session_id: display.to_string(),
                    request_id: String::new(),
                });
            if chunk.data.is_empty() || data.len() as u64 >= chunk.total {
                break;
            }
        }
        // Verify the digest and land atomically. A mismatch returns Err here,
        // which `fetch_file` turns into FileEvent::Failed with no file on disk.
        let local = land_download(self.inner.cache.dir(), display, path, name, sha256, &data)?;
        let bytes = data.len() as u64;
        Ok((local, bytes))
    }

    /// Where a fetched file lives: content-addressed by a CANONICAL digest
    /// when the item knows one, else by the hashed display+path key.
    pub(crate) fn local_file_path(&self, display: &str, path: &str, name: &str, sha256: &str) -> PathBuf {
        file_cache_path(self.inner.cache.dir(), display, path, name, sha256)
    }

    /// Upload one file: begin, chunk, commit. Returns where the server put it.
    pub(crate) async fn upload_one(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        file: Arc<dyn FileSource>,
    ) -> Result<crate::attachments::UploadedFile, String> {
        use base64::Engine as _;

        // The name is carried through VERBATIM: it is the user's, and it is what
        // the transcript captions and the link shows. The server keeps a
        // sanitised name for the path only (attachments-mcp rule 5).
        let name = file.name();
        let mime = file.mime();
        let size = file.size();
        if size > crate::attachments::MAX_BYTES {
            return Err(format!(
                "{} bytes exceeds the {} byte limit",
                size,
                crate::attachments::MAX_BYTES
            ));
        }

        let begun = self
            .attachment_call(owner, |wire| {
                crate::attachments::begin_params(wire, &name, &mime, size)
            })
            .await?;
        let upload_id = tool_json_field(&begun, "uploadId")
            .ok_or_else(|| "the server returned no uploadId".to_string())?;

        for (offset, len) in
            crate::attachments::chunk_plan(size, crate::attachments::CHUNK_BYTES)
        {
            let bytes = file.read(offset, len as u32);
            // A short read is the app failing to produce what it promised.
            // Refuse rather than upload a truncated file that commits clean.
            if bytes.len() != len {
                return Err(format!(
                    "read {} of {} bytes at offset {offset}",
                    bytes.len(),
                    len
                ));
            }
            let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
            self.attachment_call(owner, |wire| {
                crate::attachments::chunk_params(wire, &upload_id, offset, &data)
            })
            .await?;
        }

        let committed = self
            .attachment_call(owner, |wire| {
                crate::attachments::commit_params(wire, &upload_id)
            })
            .await?;
        let blob = tool_json_payload(&committed)
            .ok_or_else(|| "the server returned no commit result".to_string())?;
        let path = blob
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "the commit result had no path".to_string())?
            .to_string();
        Ok(crate::attachments::UploadedFile {
            name: blob
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&name)
                .to_string(),
            mime: blob
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or(&mime)
                .to_string(),
            bytes: blob.get("bytes").and_then(Value::as_u64).unwrap_or(size),
            path,
            sha256: blob
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// Review the turn that just ended, if this is a dev chat and the advisor is on.
    ///
    /// GLOBAL switch, DEV chats only: the whole point is that a coding session gets a
    /// second opinion without per-chat bookkeeping. Cheap to decline — two state reads —
    /// because this runs after every turn of every chat.
    pub(crate) fn spawn_advisor_review(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        snapshot: Option<crate::TurnSnapshot>,
    ) {
        // The advisor is a grouse feature, not a goose one: with the master switch off it is
        // not spawned at all, whatever its own preference says.
        if !self.features() {
            return;
        }
        let (enabled, is_dev) = {
            let state = self.inner.state.lock();
            (
                // The advisor is a sub-switch; the master can turn it off without losing it.
                state.advisor && self.features(),
                state
                    .session_modes
                    .get(&key)
                    .is_some_and(|mode| mode == crate::session::DEV_MODE),
            )
        };
        // The turn's record, captured at seal. No record means nothing to review against.
        let snapshot = snapshot.unwrap_or_default();
        let run_ids = snapshot.runs.clone();
        // A declined review is SILENT to the reader, which is right — but it left no
        // way to tell "declined at a gate" from "ran and answered nothing material",
        // and the three gates live in two different pieces of client state. One line
        // in the turn log whenever the switch is ON is the whole diagnostic: a dev
        // chat with `dev=false` is a mode the client never learned, `runs=0` a turn
        // with no tool calls, and a line with neither means it started.
        if enabled {
            self.note(format!(
                "advisor {key}: dev={is_dev} runs={} {}",
                run_ids.len(),
                if is_dev { "reviewing" } else { "skipped" }
            ));
        }
        // EVERY turn in a dev chat, tool-using or not: a turn that only talks can still be
        // wrong about the ask, and skipping those made a working advisor look dead (a
        // dev chat of prose turns produced no review at all — 2026-11-30). "nothing
        // material" keeps the quiet turns quiet, which is the silence rule's job, not a
        // gate's.
        //
        // A follow-up turn is the agent answering the advisor: reviewing it would start the
        // next follow-up, and the chat would take turns with itself forever.
        //
        // The marker is read from the SNAPSHOT (set when THAT turn sealed), not from live
        // state: taking it here meant "whichever turn is withdrawn next", so a turn the
        // reader sent in between consumed it — that turn went unreviewed and the follow-up
        // answer was reviewed in its place, which is how a review came to critique notes the
        // agent had written *about* notes (2026-12-11).
        if snapshot.followup {
            self.note(format!("advisor {key}: this turn IS the follow-up — not reviewing it"));
            return;
        }
        if !enabled || !is_dev {
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            core.review_turn(owner, key, run_ids, snapshot).await;
        });
    }

    /// The review itself: one ordinary model call on the hidden session, then
    /// truncate it back to empty so it cannot accumulate a conversation.
    ///
    /// Failure is SILENT by design. A review is a courtesy; a broken one must never
    /// surface as an error in a chat that did nothing wrong, and the cool-off in
    /// `hidden_failed` keeps it from costing a session per turn.
    pub(crate) async fn review_turn(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        run_ids: Vec<String>,
        snapshot: crate::TurnSnapshot,
    ) {
        // Its OWN slot, never the endpoint's: the run-labeller shares this busy set and
        // is still running when the turn ends (it is scheduled by the same run-end), so
        // one slot for both meant the review lost the race every single time — measured
        // 2026-11-30, a dev chat with the switch on logged `reviewing` and then nothing,
        // turn after turn. Two side channels need two slots anyway: the reply is
        // collected by position, so two prompts on one hidden session would cross.
        let slot = format!("advisor:{}", owner.label().unwrap_or_default());
        {
            let mut state = self.inner.state.lock();
            if !state.summarizer_busy.insert(slot.clone()) {
                self.note(format!("advisor {key}: side channel busy ({slot})"));
                return;
            }
        }
        // Release on EVERY exit, including an unwind. This used to be a plain
        // `remove` after the await, so one panic here left the slot held for the life
        // of the process: every later review on that endpoint returned at this `if`
        // and said nothing at all (2026-11-30 — the review "never ran" while the
        // trigger kept logging `reviewing`).
        struct ReleaseSlot(crate::Core, String);
        impl Drop for ReleaseSlot {
            fn drop(&mut self) {
                self.0.inner.state.lock().summarizer_busy.remove(&self.1);
            }
        }
        let _release = ReleaseSlot(self.clone(), slot.clone());
        self.review_turn_serial(owner, key, run_ids, snapshot, slot.clone()).await;
    }

    pub(crate) async fn review_turn_serial(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        run_ids: Vec<String>,
        snapshot: crate::TurnSnapshot,
        slot: String,
    ) {
        let store = self.store_for(&key);
        let calls = store.run_calls(&run_ids);
        // Read from the SNAPSHOT taken when the turn sealed, never from the store now: the queue
        // is drained (and the next turn may already be streaming) before this task runs.
        let crate::TurnSnapshot {
            ask,
            reply,
            steers,
            runs: _,
            epoch,
            followup: _,
        } = snapshot;
        // Review priorities are per SERVER and per PROJECT: an operator document read from the
        // chat's own goose, plus the project's `.grouse/ADVISOR.md` (which the advisor reads
        // itself, because the cwd is that server's filesystem, not ours).
        let rules = self.read_config(&owner, ADVISOR_RULES_KEY).await.unwrap_or_default();
        let cwd = owner.session_cwd(&key).unwrap_or_default();
        self.note(format!(
            "advisor {key}: {} calls, {} chars of reply, {} chars added mid-turn, {} chars of \
rules, cwd={cwd}",
            calls.len(),
            reply.len(),
            steers.len(),
            rules.len()
        ));
        let purpose = slot.clone();
        let Some((hidden, wire)) = self.hidden_session(&owner, &key, &slot, &purpose).await
        else {
            self.note(format!("advisor {key}: no hidden session"));
            return;
        };
        self.inner
            .state
            .lock()
            .summarizer_ids
            .insert(hidden.clone());
        // Published so a human send can cancel THIS call: the review is about a turn the
        // reader may already be leaving, and its answer is not worth the tokens then.
        self.inner.state.lock().advisor_review.insert(
            key.clone(),
            (owner.clone(), wire.clone()),
        );
        let params = crate::session::prompt_params(
            &Prompt {
                blocks: vec![PromptBlock::Text {
                    text: crate::advisor::prompt(&ask, &reply, &calls, &rules, &cwd, &steers),
                }],
            },
            &wire,
        );
        let sent_err = crate::session::request(owner.as_ref(), "session/prompt", params)
            .await
            .err()
            .map(|error| error.to_string());
        let text = crate::session::DispatchHost::take_summarizer_reply(self, &hidden);
        let truncated_err = crate::session::request(
            owner.as_ref(),
            "_goose/unstable/session/conversation/truncate",
            json!({ "sessionId": &wire, "truncateFrom": 0 }),
        )
        .await
        .err()
        .map(|error| error.to_string());
        {
            let mut state = self.inner.state.lock();
            state.summarizer_ids.remove(&hidden);
            state.advisor_review.remove(&key);
            if sent_err.is_some() || truncated_err.is_some() {
                state.summarizer_sessions.remove(&slot);
                state.summarizer_replies.remove(&hidden);
            }
        }
        if sent_err.is_some() || truncated_err.is_some() {
            self.note(format!(
                "advisor {key}: prompt={sent_err:?} truncate={truncated_err:?} — cooling off"
            ));
            self.hidden_failed(&purpose);
            return;
        }
        let raw = text.trim().to_string();
        // The reader has moved on: a prompt sent since this turn sealed makes
        // these notes advice about a conversation that no longer exists. In one
        // measured dev chat every follow-up (84 of 84) landed as a second user
        // message immediately before the reader's own, and the agent spent the
        // turn telling them so. Drop it here, before it becomes a row.
        if !self.advisor_epoch_current(&key, epoch) {
            self.note(format!(
                "advisor {key}: superseded by a newer turn — dropped {} note(s)",
                crate::advisor::notes(&raw).len()
            ));
            return;
        }
        // Delivered as NOTES, not as whatever the model typed: empty acknowledgements,
        // repeats and the seventh bullet are dropped here rather than drawn in the card.
        if raw.is_empty() || crate::advisor::nothing_material(&raw) {
            self.note(format!("advisor {key}: nothing material ({} chars)", raw.len()));
            return;
        }
        let notes = crate::advisor::notes(&raw);
        if notes.is_empty() {
            self.note(format!(
                "advisor {key}: nothing material ({} chars, no notes): {}",
                raw.len(),
                raw.chars().take(80).collect::<String>()
            ));
            return;
        }
        let marks = notes
            .iter()
            .map(|note| note.severity.as_str())
            .collect::<Vec<_>>()
            .join(",");
        self.note(format!(
            "advisor {key}: {} notes [{marks}] (raw {})",
            notes.len(),
            raw.len()
        ));
        let wire: Vec<crate::AdvisorNote> = notes
            .into_iter()
            .map(|note| crate::AdvisorNote {
                severity: note.severity.as_str().to_string(),
                text: note.text,
            })
            .collect();
        // A note is a ROW in the chat's stream, emitted through the store like a thought or a
        // tool call — that is what "inline" means, and it is the same signal every client
        // already renders.
        for note in &wire {
            self.store_for(&key).push_advisor_note(&note.severity, &note.text);
        }
        // …and into the cache, or the next repaint from cache is the last time the
        // reader sees them: a note is not in the server's transcript and the turn-end
        // save ran before this review. Freshness is left exactly as the turn decided.
        self.save_cache_keeping_stamp(&key);
        // The listener event stays for clients that want the batch (and for the log); the notes
        // are also what the agent answers, in one follow-up turn of its own.
        self.inner.listener.on_advisor_report(key.clone(), wire.clone());
        self.queue_advisor_notes(&key, &wire);
        self.maybe_follow_up(&key);
    }

    /// Is `epoch` still the chat's human-send epoch? False means the reader sent a
    /// prompt after the reviewed turn sealed, so its notes describe a conversation
    /// that no longer exists.
    pub(crate) fn advisor_epoch_current(&self, key: &str, epoch: u64) -> bool {
        self.inner.state.lock().advisor_epoch.get(key).copied().unwrap_or(0) == epoch
    }

    /// Hold the notes until the agent can answer them (`Core::maybe_follow_up`).
    ///
    /// Normally that is the same second: the review runs after the turn, the chat is idle, and a
    /// follow-up goes out immediately. The hold is for the other case — a review that lands while
    /// the user has already started the next turn, or a peer that is not ready — where the notes
    /// wait for `finish_turn` instead of being dropped.
    ///
    /// Merged, not replaced: two unread sets can exist at once. Same guard as the review itself —
    /// a repeat is dropped by fingerprint, and the whole carry is capped.
    fn queue_advisor_notes(&self, key: &str, notes: &[crate::AdvisorNote]) {
        if notes.is_empty() {
            return;
        }
        let mut state = self.inner.state.lock();
        let held = state.advisor_notes.entry(key.to_string()).or_default();
        for note in notes {
            let print = crate::advisor::fingerprint(&note.text);
            if held
                .iter()
                .any(|have| crate::advisor::fingerprint(&have.text) == print)
            {
                continue;
            }
            if held.len() >= crate::advisor::MAX_NOTES {
                break;
            }
            held.push(note.clone());
        }
        let total = held.len();
        drop(state);
        self.note(format!("advisor {key}: {total} notes waiting for the agent"));
    }

    /// Ask the model for a one-line label per tool run of the turn that just
    /// ended. The provisional label (the run's own thinking, condensed by the
    /// store) stands wherever the model does not answer, so this is pure
    /// improvement — and it runs after the turn, so it never delays a reply.
    pub(crate) fn spawn_run_summaries(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        run_ids: Vec<String>,
        ask: String,
    ) {
        // Tool-run labels are a grouse invention too (a hidden model call per turn), so the
        // master switch turns them off with everything else.
        if !self.features() {
            return;
        }
        let (enabled, run_ids, already, counts) = {
            let mut state = self.inner.state.lock();
            let ids = run_ids;
            // Steps the live passes already labelled while the turn ran are done;
            // the rest of the turn (including the step that was still open) is
            // this pass's work. The bookkeeping is per turn.
            let already = std::mem::take(&mut state.labeled_runs);
            let counts = state.label_counts.clone();
            (state.run_summaries, ids, already, counts)
        };
        if !enabled {
            return;
        }
        let store = self.store_for(&key);
        let last_run = run_ids.last().cloned();
        let runs: Vec<LabelRun> = run_ids
            .into_iter()
            .filter_map(|id| {
                store
                    .run_framing(&id)
                    .map(|(thought, tools, narration, calls)| LabelRun {
                        id,
                        thought,
                        tools,
                        narration,
                        calls,
                    })
            })
            // A phase labelled mid-turn was labelled from the calls it had THEN.
            // The open one is rewritten only if it GREW since (so a phase the
            // live pass just named is not paid for twice); the rest are done.
            .filter(|run| {
                if Some(&run.id) == last_run.as_ref() {
                    counts.get(&run.id).copied().unwrap_or(0) < run.calls
                } else {
                    !already.contains(&run.id)
                }
            })
            // A long turn is many phases; one with an unusually long loop is
            // capped so the request stays a short one. Steps past the cap keep
            // their provisional label rather than waiting for a rewrite.
            .take(MAX_SUMMARIZED_STEPS)
            .collect();
        if runs.is_empty() {
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            core.rewrite_run_labels(owner, key, runs, Some(ask)).await;
        });
    }

    /// A step just closed: label it NOW, while the turn is still running.
    ///
    /// Debounced by a generation counter, so a burst of steps (a fast tool loop)
    /// becomes one request per quiet gap instead of one per step, and only the
    /// steps that are actually finished are sent — the one running keeps its
    /// provisional label until the turn ends.
    pub(crate) fn schedule_step_labels(&self, key: &str) {
        let gen = {
            let mut state = self.inner.state.lock();
            if !state.run_summaries {
                return;
            }
            state.label_gen += 1;
            state.label_gen
        };
        let core = self.clone();
        let key = key.to_string();
        crate::roam::runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            core.label_closed_steps(gen, key).await;
        });
    }

    pub(crate) async fn label_closed_steps(&self, gen: u64, key: String) {
        let (enabled, ids, labeled, ask) = {
            let state = self.inner.state.lock();
            if state.label_gen != gen {
                return; // a newer step superseded this pass
            }
            (
                state.run_summaries,
                state.turn_runs.get(&key).cloned().unwrap_or_default(),
                state.labeled_runs.clone(),
                state.turn_ask.get(&key).cloned().unwrap_or_default(),
            )
        };
        if !enabled {
            return;
        }
        let Some(owner) = self.owner_for(&key) else {
            return;
        };
        let store = self.store_for(&key);
        let runs: Vec<LabelRun> = unlabeled_steps(&ids, &labeled)
            .into_iter()
            // The last run is the one that just OPENED — `step_closed` fires when a
            // call starts a new phase, so what closed is the phase before it. The
            // open one is labelled by its own live pass (`schedule_open_label`) and
            // once more at the end of the turn, from the whole phase.
            .filter(|id| Some(id) != ids.last())
            .filter_map(|id| {
                store
                    .run_framing(&id)
                    .map(|(thought, tools, narration, calls)| LabelRun {
                        id,
                        thought,
                        tools,
                        narration,
                        calls,
                    })
            })
            .collect();
        if runs.is_empty() {
            return;
        }
        self.rewrite_run_labels(owner, key, runs, Some(ask)).await;
    }

    /// Label the phase that is STILL OPEN, while the turn runs.
    ///
    /// This is the difference between a chip that says something as soon as there
    /// is something to say and one that only learns its name after the turn ends.
    /// A silent loop keeps one phase open until the turn does, so without this the
    /// only model-written label for the common case landed after `run_ended` —
    /// which read as "the previous turn's summary appears just as the next one
    /// starts".
    ///
    /// Budgeted per run: a growing phase improves a few times (`MAX_LIVE_LABELS`),
    /// never once per call, and never more often than `LABEL_MIN_GAP_MS`.
    pub(crate) fn schedule_open_label(&self, key: &str, run_id: &str) {
        if !self.features() || !self.inner.state.lock().run_summaries {
            return;
        }
        let core = self.clone();
        let key = key.to_string();
        let run = run_id.to_string();
        crate::roam::runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(LABEL_OPEN_DEBOUNCE_MS)).await;
            core.label_open_step(key, run).await;
        });
    }

    async fn label_open_step(&self, key: String, run_id: String) {
        let (enabled, ask) = {
            let state = self.inner.state.lock();
            (
                state.run_summaries,
                state.turn_ask.get(&key).cloned().unwrap_or_default(),
            )
        };
        if !enabled {
            return;
        }
        // The end-of-turn pass owns the last phase once the turn is over; a live
        // pass that wakes late would be a second request for the same framing.
        if !self.inner.state.lock().in_flight.contains(&key) {
            return;
        }
        let Some(owner) = self.owner_for(&key) else {
            return;
        };
        let store = self.store_for(&key);
        let Some((thought, tools, narration, calls)) = store.run_framing(&run_id) else {
            return;
        };
        {
            let mut state = self.inner.state.lock();
            let now = std::time::Instant::now();
            let attempts = state.label_attempts.get(&run_id).copied().unwrap_or(0);
            if attempts >= MAX_LIVE_LABELS {
                return;
            }
            if let Some(last) = state.label_last.get(&run_id).copied() {
                if now.duration_since(last) < std::time::Duration::from_millis(LABEL_MIN_GAP_MS) {
                    return;
                }
            }
            state.label_attempts.insert(run_id.clone(), attempts + 1);
            state.label_last.insert(run_id.clone(), now);
        }
        self.rewrite_run_labels(
            owner,
            key,
            vec![LabelRun {
                id: run_id,
                thought,
                tools,
                narration,
                calls,
            }],
            Some(ask),
        )
        .await;
    }

    /// Pin the operator's advisor model on a freshly minted hidden session, if the
    /// server advertises one (see [`ADVISOR_MODEL_KEY`]).
    ///
    /// Best effort, and LOUD on refusal — unlike the review itself. A review that fails
    /// is nobody's problem, but an env var that names a model the provider does not serve
    /// would otherwise make the advisor silently never work again (the cool-off then
    /// stops even the retries that would have shown it).
    pub(crate) async fn pin_advisor_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
    ) {
        self.pin_model(owner, wire, ADVISOR_PROVIDER_KEY, ADVISOR_MODEL_KEY, "advisor")
            .await;
    }

    /// Pin the operator's label model on the summarizer's hidden session, if one
    /// is configured (see [`LABEL_MODEL_KEY`]). Unset is the normal case and
    /// means "whatever model the chat uses".
    pub(crate) async fn pin_label_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
    ) {
        self.pin_model(owner, wire, LABEL_PROVIDER_KEY, LABEL_MODEL_KEY, "labels")
            .await;
    }

    async fn pin_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
        provider_key: &str,
        model_key: &str,
        what: &str,
    ) {
        let provider = self.read_config(owner, provider_key).await;
        let model = self.read_config(owner, model_key).await;
        for params in crate::advisor::model_pin_params(wire, provider.as_deref(), model.as_deref())
        {
            if let Err(error) =
                crate::session::request(owner.as_ref(), "session/set_config_option", params.clone())
                    .await
            {
                eprintln!(
                    "grouse-core: {what} model pin refused ({}) — {}",
                    params.get("configId").and_then(Value::as_str).unwrap_or("?"),
                    error
                );
            }
        }
    }

    /// A non-secret config value from the SERVER (`_goose/unstable/config/read`), which
    /// checks the server process environment before its config.yaml. `None` when the key
    /// is absent — which is the normal case, not an error.
    pub(crate) async fn read_config(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
    ) -> Option<String> {
        let reply = crate::session::request(
            owner.as_ref(),
            "_goose/unstable/config/read",
            json!({ "key": key, "isSecret": false }),
        )
        .await
        .ok()?;
        reply
            .get("value")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }

    /// The hidden session a side-channel model call runs on, minted on first use.
    ///
    /// `_meta.hidden` keeps it out of every session list, and it lives on the CHAT'S
    /// OWN connection so the call cannot cross transports. `slot` is the per-endpoint
    /// key it is filed under (one hidden session per connection), `purpose` the
    /// cool-off label. `None` means "do not try now": the path failed recently, so a
    /// session minted here would be another agent for nothing.
    ///
    /// The caller must register the returned display id in `summarizer_ids` before
    /// prompting — that is what routes its chunks away from every client store.
    pub(crate) async fn hidden_session(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
        slot: &str,
        purpose: &str,
    ) -> Option<(String, String)> {
        if let Some(pair) = self
            .inner
            .state
            .lock()
            .summarizer_sessions
            .get(slot)
            .cloned()
        {
            return Some(pair);
        }
        if !self.hidden_ready(purpose) {
            return None;
        }
        let cwd = owner
            .session_cwd(key)
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or_else(|| {
                if owner.label().is_none() {
                    self.resolve_cwd(key)
                } else {
                    String::new()
                }
            });
        // `session/new` REFUSES a cwd that is not absolute, and an empty one is the
        // silent version of that failure: the mint is refused, the purpose cools off,
        // and the side channel reads as "never ran". Say so instead of sending "".
        if cwd.is_empty() {
            self.note(format!(
                "hidden-session {purpose}: no cwd for {key} — not minting"
            ));
            self.hidden_failed(purpose);
            return None;
        }
        // Both side channels are minimal on purpose. goose attaches EVERY enabled
        // extension (and its tool schemas) to a new session by default, so the first
        // label of a session cost 99,674 input tokens and 55.7 s, and the first
        // advisor review the same (measured 2026-12-05).
        //
        // * The labeller needs no extensions at all: ~2,300 tokens, under 3 s.
        // * The advisor needs to LOOK — read, grep, list — and to read the project's
        //   `.grouse/ADVISOR.md`, which is exactly the `developer` extension: 3,402
        //   tokens, under 3 s. It does not need the chat's nextcloud/kagi/hass/…
        //   surface, and carrying it also meant the review paid for a 99k prefill
        //   every time its hidden session was minted.
        let meta = if purpose.starts_with("labels") {
            json!({ "hidden": true, "enabledExtensions": [] })
        } else if purpose.starts_with("advisor") {
            json!({
                "hidden": true,
                "enabledExtensions": [{ "type": "platform", "name": "developer" }],
            })
        } else {
            json!({ "hidden": true })
        };
        let params = json!({
            "cwd": cwd,
            "mcpServers": [],
            "_meta": meta,
        });
        let reply = match crate::session::request(owner.as_ref(), "session/new", params).await {
            Ok(reply) => reply,
            // A server that does not accept the extension SHAPE must not lose the
            // advisor. Retry once with the default set: expensive, but a review that
            // runs beats a review that never does.
            Err(error) if purpose.starts_with("advisor") => {
                let fallback = json!({
                    "cwd": cwd,
                    "mcpServers": [],
                    "_meta": { "hidden": true },
                });
                match crate::session::request(owner.as_ref(), "session/new", fallback).await {
                    Ok(reply) => {
                        self.note(format!(
                            "hidden-session {purpose}: minimal tool set refused ({error}) — \
                             retrying with the default extensions"
                        ));
                        reply
                    }
                    Err(error) => {
                        self.note(format!("hidden-session {purpose}: session/new failed — {error}"));
                        self.hidden_failed(purpose);
                        return None;
                    }
                }
            }
            Err(error) => {
                // The server's own reason, not just "it did not work": a rejected mint
                // (a cwd it will not take, a hidden session it refuses) is otherwise
                // indistinguishable from a dead link, and the cool-off hides it.
                self.note(format!("hidden-session {purpose}: session/new failed — {error}"));
                self.hidden_failed(purpose);
                return None;
            }
        };
        let Some(wire) = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            self.note(format!(
                "hidden-session {purpose}: no sessionId in reply — {}",
                reply.to_string().chars().take(200).collect::<String>()
            ));
            self.hidden_failed(purpose);
            return None;
        };
        let hidden = crate::session::display_id(owner.label().as_deref(), &wire);
        self.inner
            .state
            .lock()
            .summarizer_sessions
            .insert(slot.to_string(), (hidden.clone(), wire.clone()));
        self.hidden_created(purpose);
        // The advisor and the label summarizer each honour their OWN operator
        // keys, and neither follows the chat's model picker: a review and a chip
        // label are not the conversation.
        if purpose.starts_with("advisor") {
            self.pin_advisor_model(owner, &wire).await;
        } else if purpose.starts_with("labels") {
            self.pin_label_model(owner, &wire).await;
            // A label is a few words: a reasoning model that spends its budget
            // thinking answers with an empty string (measured on Qwen4-35B-A3B:
            // thinking on + a small cap -> ""), and even when it does answer the
            // thinking is pure latency. Turn effort off when the session offers
            // it; a model that does not is simply left alone.
            let offers_off = crate::session::parse_config_options(&reply)
                .iter()
                .any(|option| {
                    option.id == "thinking_effort"
                        && (option.choices.is_empty()
                            || option.choices.iter().any(|choice| choice.value == "off"))
                });
            if offers_off {
                let _ = crate::session::request(
                    owner.as_ref(),
                    "session/set_config_option",
                    json!({ "sessionId": &wire, "configId": "thinking_effort", "value": "off" }),
                )
                .await;
            }
        }
        Some((hidden, wire))
    }

    /// One hidden session on the CHAT'S OWN connection (main or peer). Its
    /// `session/update` chunks are intercepted centrally by `session::dispatch`
    /// via the summarizer ids, so they never touch a client store.
    ///
    /// Serialised per endpoint: a live pass and the end-of-turn pass would
    /// otherwise prompt the SAME hidden session at once and apply each other's
    /// labels (the reply is matched to the request by position).
    pub(crate) async fn rewrite_run_labels(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        mut runs: Vec<LabelRun>,
        ask: Option<String>,
    ) {
        // `labels:<endpoint>`: separate from the advisor's slot for the reason above,
        // and the same string it already used as its PURPOSE, so its cool-off and the
        // `hidden-session labels:… created` line are unchanged.
        let slot = format!("labels:{}", owner.label().unwrap_or_default());
        let ask = ask
            .filter(|a| !a.trim().is_empty())
            .or_else(|| {
                self.inner
                    .state
                    .lock()
                    .turn_ask
                    .get(&key)
                    .cloned()
                    .filter(|a| !a.trim().is_empty())
            })
            .unwrap_or_default();
        loop {
            if !self.inner.state.lock().summarizer_busy.insert(slot.clone()) {
                // A pass is in flight, and its request was built before these steps
                // closed. Queue them instead of dropping them: the finishing pass
                // drains the queue, so the turn's last step still gets its rewrite
                // (dropping it left that step on its provisional label for good).
                //
                // The same run can arrive twice (a live pass, then the phase closed):
                // keep the NEWER framing, which has more calls in it.
                let mut state = self.inner.state.lock();
                let queued = state.label_pending.entry(slot.clone()).or_default();
                for run in runs {
                    match queued.iter_mut().find(|q| q.id == run.id) {
                        Some(existing) => *existing = run,
                        None => queued.push(run),
                    }
                }
                return;
            }
            // Anything queued while we waited for the slot joins this request.
            {
                let mut state = self.inner.state.lock();
                if let Some(mut queued) = state.label_pending.remove(&slot) {
                    for run in queued.drain(..) {
                        match runs.iter_mut().find(|r| r.id == run.id) {
                            Some(existing) => *existing = run,
                            None => runs.push(run),
                        }
                    }
                }
            }
            self.rewrite_run_labels_serial(
                owner.clone(),
                key.clone(),
                runs.clone(),
                slot.clone(),
                ask.clone(),
            )
            .await;
            self.inner.state.lock().summarizer_busy.remove(&slot);
            // A step that closed while this pass ran was queued: label it now
            // rather than waiting for the next turn.
            let next = self
                .inner
                .state
                .lock()
                .label_pending
                .remove(&slot)
                .unwrap_or_default();
            if next.is_empty() {
                return;
            }
            runs = next;
        }
    }

    pub(crate) async fn rewrite_run_labels_serial(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        runs: Vec<LabelRun>,
        slot: String,
        ask: String,
    ) {
        let purpose = slot.clone();
        let Some((hidden, wire)) = self.hidden_session(&owner, &key, &slot, &purpose).await
        else {
            return;
        };
        self.inner
            .state
            .lock()
            .summarizer_ids
            .insert(hidden.clone());

        let body = crate::summarize::prompt(
            &runs
                .iter()
                .map(|run| (run.thought.clone(), run.tools.clone(), run.narration.clone()))
                .collect::<Vec<_>>(),
            &ask,
        );
        let params = crate::session::prompt_params(
            &Prompt {
                blocks: vec![PromptBlock::Text { text: body }],
            },
            &wire,
        );
        let sent_err = crate::session::request(owner.as_ref(), "session/prompt", params)
            .await
            .err()
            .map(|error| error.to_string());
        let text = crate::session::DispatchHost::take_summarizer_reply(self, &hidden);
        // Empty the hidden session: its context must not grow turn on turn.
        let truncated_err = crate::session::request(
            owner.as_ref(),
            "_goose/unstable/session/conversation/truncate",
            json!({ "sessionId": &wire, "truncateFrom": 0 }),
        )
        .await
        .err()
        .map(|error| error.to_string());
        {
            let mut state = self.inner.state.lock();
            state.summarizer_ids.remove(&hidden);
            if sent_err.is_some() || truncated_err.is_some() {
                // The hidden session is unusable (the link replaced it, or its
                // context could not be emptied): recreate it next turn — after a
                // cool-off, or a path that keeps failing mints one per pass.
                state.summarizer_sessions.remove(&slot);
                state.summarizer_replies.remove(&hidden);
            }
        }
        if sent_err.is_some() || truncated_err.is_some() {
            self.note(format!(
                "labels {key}: prompt={sent_err:?} truncate={truncated_err:?} — cooling off"
            ));
            self.hidden_failed(&purpose);
            return;
        }
        let store = self.store_for(&key);
        let parsed = crate::summarize::parse_labels(&text);
        // Labels are matched to runs by POSITION, so a reply that skips, merges
        // or renumbers an item would put the wrong line on the wrong chip. Apply
        // only when the reply covers every run exactly once; otherwise keep the
        // provisional labels, which are at least each run's own words.
        if !crate::summarize::covers(runs.len(), &parsed) {
            self.note(format!(
                "labels {key}: reply did not cover {} run(s) ({:?}) — keeping provisional labels",
                runs.len(),
                parsed
            ));
            return;
        }
        let mut applied = Vec::new();
        for (n, label) in parsed {
            if let Some(run) = runs.get(n - 1) {
                store.set_run_summary(&run.id, &label);
                applied.push((run.id.clone(), run.calls));
            }
        }
        // Remember what carries a model label so a later pass of the same turn
        // does not ask for it again, and how many calls it had: the end-of-turn
        // pass rewrites a phase only if it has grown since.
        {
            let mut state = self.inner.state.lock();
            for (id, calls) in applied {
                state.labeled_runs.insert(id.clone());
                state.label_counts.insert(id, calls);
            }
        }
    }

    /// `session/set_config_option` for one chat.
    ///
    /// A config pick is IDEMPOTENT and a roam chat is a machine away, so a link
    /// that blinks mid-request is not a refused change: the peer never saw it.
    /// The old code reported both the same way ("{config} change didn't reach
    /// the session"), which is what the phone showed for a plain network blip.
    ///
    /// So: when the endpoint is no longer ready, park the pick against THIS
    /// session and stay quiet — the ready-flush re-sends it, the same rule a
    /// queued prompt follows. While the endpoint is still ready, retry once
    /// (a blip the link rides out); if both attempts are refused by a connected
    /// peer, that IS a failure and the alert carries the peer's own words.
    pub(crate) fn spawn_set_config(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        session_id: String,
        config_id: String,
        value: String,
    ) {
        let core = self.clone();
        let key = session_id.clone();
        crate::roam::runtime().spawn(async move {
            let params = json!({
                "sessionId": owner.wire_id(&session_id),
                "configId": config_id,
                "value": value,
            });
            let mut outcome =
                crate::session::request(owner.as_ref(), "session/set_config_option", params.clone())
                    .await;
            if outcome.is_err() {
                if !owner.accepts_prompt() {
                    // The link went away under the request (roam blip, a phone
                    // changing networks). Nothing is wrong with the PICK: park it
                    // for this chat and let the ready-flush deliver it.
                    core.requeue(
                        &key,
                        PendingIntent::SetConfig(config_id.clone(), value.clone()),
                    );
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                outcome = crate::session::request(
                    owner.as_ref(),
                    "session/set_config_option",
                    params,
                )
                .await;
            }
            match outcome {
                Ok(reply) => {
                    let options = crate::session::parse_config_options(&reply);
                    core.on_config_reply(options);
                    core.refresh_stamp(&key, false);
                }
                Err(error) => {
                    // Connected, and still refused: the pick did not land and the
                    // user cannot tell "slow" from "refused" without being told
                    // why. Emit an advisory — NOT ConnectionStatus::Error — so the
                    // status line explains it while the connection stays up.
                    let message =
                        format!("{config_id} change didn't reach the session ({key}): {error}");
                    core.note(message.clone());
                    core.alert(message);
                }
            }
        });
    }
}
