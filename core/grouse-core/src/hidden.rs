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
            crate::session::request(owner.as_ref(), "_goose/unstable/tools/call", build(&wire))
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
                crate::session::request(owner.as_ref(), "_goose/unstable/tools/call", params)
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
    ) {
        let (enabled, is_dev, run_ids) = {
            let state = self.inner.state.lock();
            (
                state.advisor,
                state
                    .session_modes
                    .get(&key)
                    .is_some_and(|mode| mode == crate::session::DEV_MODE),
                // A CLONE: the summariser consumes this list a moment later.
                state.turn_runs.get(&key).cloned().unwrap_or_default(),
            )
        };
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
        // A follow-up turn is the agent answering the advisor: reviewing it would start the
        // next follow-up, and the chat would take turns with itself forever.
        if self.inner.state.lock().advisor_followup.remove(&key) {
            self.note(format!("advisor {key}: this turn IS the follow-up — not reviewing it"));
            return;
        }
        if !enabled || !is_dev {
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            core.review_turn(owner, key, run_ids).await;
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
        self.review_turn_serial(owner, key, run_ids, slot.clone()).await;
    }

    pub(crate) async fn review_turn_serial(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        run_ids: Vec<String>,
        slot: String,
    ) {
        let store = self.store_for(&key);
        let calls = store.run_calls(&run_ids);
        // The turn's own reply, so the review can check what the agent CLAIMED as well as
        // what it ran. Everything said after the last user message belongs to this turn.
        let reply = {
            let transcript = store.transcript();
            let mut said: Vec<&str> = transcript
                .iter()
                .rev()
                .take_while(|message| message.role != "user")
                .filter(|message| message.role == "assistant")
                .map(|message| message.content.as_str())
                .collect();
            said.reverse();
            said.join("\n\n")
        };
        // What the user asked, because "unfinished work" is measured against it.
        // The ask the TURN answered, captured at send. Reading "the last user message" from the
        // transcript was wrong whenever someone typed while the turn ran — the review then
        // measured the work against a request the turn never saw (2026-12-01).
        let ask = self
            .inner
            .state
            .lock()
            .turn_ask
            .get(&key)
            .cloned()
            .unwrap_or_default();
        // Review priorities are per SERVER and per PROJECT: an operator document read from the
        // chat's own goose, plus the project's `.grouse/ADVISOR.md` (which the advisor reads
        // itself, because the cwd is that server's filesystem, not ours).
        let rules = self.read_config(&owner, ADVISOR_RULES_KEY).await.unwrap_or_default();
        let cwd = owner.session_cwd(&key).unwrap_or_default();
        self.note(format!(
            "advisor {key}: {} calls, {} chars of reply, {} chars of rules, cwd={cwd}",
            calls.len(),
            reply.len(),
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
        let params = crate::session::prompt_params(
            &Prompt {
                blocks: vec![PromptBlock::Text {
                    text: crate::advisor::prompt(&ask, &reply, &calls, &rules, &cwd),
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
        // Delivered as NOTES, not as whatever the model typed: empty acknowledgements,
        // repeats and the seventh bullet are dropped here rather than drawn in the card.
        let raw = text.trim().to_string();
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
        // The listener event stays for clients that want the batch (and for the log), and the
        // agent gets one new turn to answer the notes.
        self.inner.listener.on_advisor_report(key.clone(), wire.clone());
        self.maybe_follow_up(&owner, &key, &wire);
    }

    /// Give the notes to the AGENT as one new turn, not as a system prompt.
    ///
    /// A system-prompt extra is re-sent on every inference until it is replaced, so the agent
    /// would keep re-reading old advice forever and nothing would ever act on it. One new turn
    /// does what the review is for: the agent reads the notes, fixes what it agrees with, and
    /// says why where it does not — and the exchange lands in the transcript where the user can
    /// see it (docs/ADVISOR.md, "the agent reads the notes").
    ///
    /// Exactly one follow-up per reviewed turn, and the follow-up turn is never reviewed
    /// itself, or a chat with a cautious advisor would talk to itself forever.
    fn maybe_follow_up(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
        notes: &[crate::AdvisorNote],
    ) {
        // Nits are not worth a turn, and a review with nothing but nits is a quiet review.
        let pressed = notes
            .iter()
            .any(|note| note.severity.eq_ignore_ascii_case("blocker") || note.severity.eq_ignore_ascii_case("concern"));
        if !pressed {
            return;
        }
        {
            let mut state = self.inner.state.lock();
            if state.advisor_followup.contains(key) {
                return;
            }
            state.advisor_followup.insert(key.to_string());
        }
        let mut text = String::from(
            "Your advisor reviewed the last turn (a second model's notes on your work; weigh \
them — advice, not orders):\n",
        );
        for note in notes {
            text.push_str(&format!("- [{}] {}\n", note.severity, note.text));
        }
        text.push_str(
            "\nIf any of that is right, fix it now and say briefly what you changed. If none of \
it is, say why — do not repeat your previous answer.\n",
        );
        self.note(format!(
            "advisor {key}: following up in one new turn ({} notes)",
            notes.len()
        ));
        self.spawn_prompt(
            owner.clone(),
            key.to_string(),
            Prompt {
                blocks: vec![PromptBlock::Text { text }],
            },
            Vec::new(),
        );
    }

    /// A review taken WHILE the turn is still running (docs/ADVISOR.md, phase 4).
    ///
    /// Called at a step boundary, like the run-labeller, so the delta is "what the agent did
    /// since the last look". Budgeted per turn and paced, because a long agent loop closes
    /// hundreds of steps (measured: 1,637 runs in one turn) and a review per step would cost
    /// more than the turn it is watching.
    ///
    /// Deliberately a SEPARATE hidden session from the post-turn review: the two must not
    /// collide on the side-channel slot, and the post-turn one is the authoritative read of
    /// the finished turn.
    pub(crate) fn schedule_live_advisor(&self, key: &str) {
        let (owner, run_ids, raised) = {
            let mut state = self.inner.state.lock();
            if !state.advisor {
                return;
            }
            let is_dev = state
                .session_modes
                .get(key)
                .is_some_and(|mode| mode == crate::session::DEV_MODE);
            if !is_dev || !state.in_flight.contains(key) || state.advisor_followup.contains(key) {
                return;
            }
            let runs = state.turn_runs.get(key).cloned().unwrap_or_default();
            let live = state.live_advisor.entry(key.to_string()).or_default();
            if live.count >= LIVE_REVIEWS_PER_TURN
                || runs.len() <= live.reviewed_runs
                || live
                    .last_at
                    .is_some_and(|at| at.elapsed() < LIVE_REVIEW_GAP)
            {
                return;
            }
            live.count += 1;
            live.reviewed_runs = runs.len();
            live.last_at = Some(std::time::Instant::now());
            let raised = live.raised.iter().cloned().collect::<Vec<_>>();
            (self.owner_for(key), runs, raised)
        };
        let Some(owner) = owner else {
            return;
        };
        let core = self.clone();
        let key = key.to_string();
        crate::roam::runtime().spawn(async move {
            let said = core.live_review(owner, key.clone(), run_ids, raised).await;
            if said.is_empty() {
                return;
            }
            let mut state = core.inner.state.lock();
            if let Some(live) = state.live_advisor.get_mut(&key) {
                live.raised.extend(said);
            }
        });
    }

    /// One mid-turn review. Returns the fingerprints it delivered, so the caller can keep the
    /// turn's set of already-raised notes (the hidden session is truncated after each use, so
    /// the model itself has no memory of what it said).
    async fn live_review(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        run_ids: Vec<String>,
        raised: Vec<String>,
    ) -> Vec<String> {
        let store = self.store_for(&key);
        let calls = store.run_calls(&run_ids);
        if calls.is_empty() {
            return Vec::new();
        }
        // The ask the TURN answered, captured at send. Reading "the last user message" from the
        // transcript was wrong whenever someone typed while the turn ran — the review then
        // measured the work against a request the turn never saw (2026-12-01).
        let ask = self
            .inner
            .state
            .lock()
            .turn_ask
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let label = owner.label().unwrap_or_default();
        let slot = format!("advisor-live:{label}");
        let purpose = format!("live:{label}");
        let Some((hidden, wire)) = self.hidden_session(&owner, &key, &slot, &purpose).await else {
            return Vec::new();
        };
        self.inner
            .state
            .lock()
            .summarizer_ids
            .insert(hidden.clone());
        let params = crate::session::prompt_params(
            &Prompt {
                blocks: vec![PromptBlock::Text {
                    text: crate::advisor::live_prompt(&ask, &calls, &raised),
                }],
            },
            &wire,
        );
        let sent_err = crate::session::request(owner.as_ref(), "session/prompt", params)
            .await
            .err()
            .map(|error| error.to_string());
        let raw = crate::session::DispatchHost::take_summarizer_reply(self, &hidden);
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
                state.summarizer_sessions.remove(&slot);
                state.summarizer_replies.remove(&hidden);
            }
        }
        if sent_err.is_some() || truncated_err.is_some() {
            self.note(format!(
                "live advisor {key}: prompt={sent_err:?} truncate={truncated_err:?} — cooling off"
            ));
            self.hidden_failed(&purpose);
            return Vec::new();
        }
        let notes = crate::advisor::notes(&raw);
        if notes.is_empty() {
            self.note(format!("live advisor {key}: nothing new ({} chars)", raw.len()));
            return Vec::new();
        }
        // Only what has not been said this turn: the model cannot see its own earlier notes,
        // so the core is the only thing that can hold the turn's memory.
        let already: std::collections::HashSet<String> =
            raised.iter().map(|note| crate::advisor::fingerprint(note)).collect();
        let fresh: Vec<crate::advisor::Note> = notes
            .into_iter()
            .filter(|note| !already.contains(&crate::advisor::fingerprint(&note.text)))
            .collect();
        if fresh.is_empty() {
            self.note(format!("live advisor {key}: only repeats"));
            return Vec::new();
        }
        let marks = fresh
            .iter()
            .map(|note| note.severity.as_str())
            .collect::<Vec<_>>()
            .join(",");
        self.note(format!(
            "live advisor {key}: {} notes [{marks}] while the turn runs",
            fresh.len()
        ));
        let fingerprints = fresh
            .iter()
            .map(|note| crate::advisor::fingerprint(&note.text))
            .collect::<Vec<_>>();
        let wire_notes: Vec<crate::AdvisorNote> = fresh
            .into_iter()
            .map(|note| crate::AdvisorNote {
                severity: note.severity.as_str().to_string(),
                text: note.text,
            })
            .collect();
        // A LIVE note is a row in the stream like the others (that IS the delivery), but it does
        // not wake the agent: injecting advice into work that is still moving, on a model's
        // say-so, is the thing the post-turn review exists to do instead.
        for note in &wire_notes {
            self.store_for(&key).push_advisor_note(&note.severity, &note.text);
        }
        self.inner.listener.on_advisor_report(key, wire_notes);
        fingerprints
    }

    /// Ask the model for a one-line label per tool run of the turn that just
    /// ended. The provisional label (the run's own thinking, condensed by the
    /// store) stands wherever the model does not answer, so this is pure
    /// improvement — and it runs after the turn, so it never delays a reply.
    pub(crate) fn spawn_run_summaries(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
    ) {
        let (enabled, run_ids, already) = {
            let mut state = self.inner.state.lock();
            let ids = state.turn_runs.remove(&key).unwrap_or_default();
            // Steps the live passes already labelled while the turn ran are done;
            // the rest of the turn (including the step that was still open) is
            // this pass's work. The bookkeeping is per turn.
            let already = std::mem::take(&mut state.labeled_runs);
            (state.run_summaries, ids, already)
        };
        if !enabled {
            return;
        }
        let store = self.store_for(&key);
        let last_run = run_ids.last().cloned();
        let runs: Vec<(String, String, Vec<String>)> = run_ids
            .into_iter()
            // A step labelled mid-turn was labelled from the calls it had THEN;
            // the last one may have gained calls since, so it is rewritten once
            // more now that the turn is closed. The rest are done.
            .filter(|id| Some(id) == last_run.as_ref() || !already.contains(id))
            // One step per thinking burst means a long loop is many labels; a
            // turn with an unusually long loop is capped so the request stays a
            // short one. Steps past the cap keep their provisional label (the
            // thinking's own first line) rather than waiting for a rewrite.
            .take(MAX_SUMMARIZED_STEPS)
            .filter_map(|id| {
                store
                    .run_framing(&id)
                    .map(|(thought, tools)| (id, thought, tools))
            })
            .collect();
        if runs.is_empty() {
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            core.rewrite_run_labels(owner, key, runs).await;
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
        let (enabled, ids, labeled) = {
            let state = self.inner.state.lock();
            if state.label_gen != gen {
                return; // a newer step superseded this pass
            }
            (
                state.run_summaries,
                state.turn_runs.get(&key).cloned().unwrap_or_default(),
                state.labeled_runs.clone(),
            )
        };
        if !enabled {
            return;
        }
        let Some(owner) = self.owner_for(&key) else {
            return;
        };
        let store = self.store_for(&key);
        let runs: Vec<(String, String, Vec<String>)> = unlabeled_steps(&ids, &labeled)
            .into_iter()
            .filter_map(|id| {
                store
                    .run_framing(&id)
                    .map(|(thought, tools)| (id, thought, tools))
            })
            .collect();
        if runs.is_empty() {
            return;
        }
        self.rewrite_run_labels(owner, key, runs).await;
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
        let provider = self.read_config(owner, ADVISOR_PROVIDER_KEY).await;
        let model = self.read_config(owner, ADVISOR_MODEL_KEY).await;
        for params in crate::advisor::model_pin_params(wire, provider.as_deref(), model.as_deref())
        {
            if let Err(error) =
                crate::session::request(owner.as_ref(), "session/set_config_option", params.clone())
                    .await
            {
                eprintln!(
                    "grouse-core: advisor model pin refused ({}) — {}",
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
            json!({ "key": key }),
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
        let params = json!({
            "cwd": cwd,
            "mcpServers": [],
            "_meta": { "hidden": true },
        });
        let reply = match crate::session::request(owner.as_ref(), "session/new", params).await {
            Ok(reply) => reply,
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
        // Only the advisor honours the operator's model: the summarizer's labels are a
        // few words and should not change because someone picked a reviewer.
        if purpose.starts_with("advisor") {
            self.pin_advisor_model(owner, &wire).await;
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
        runs: Vec<(String, String, Vec<String>)>,
    ) {
        // `labels:<endpoint>`: separate from the advisor's slot for the reason above,
        // and the same string it already used as its PURPOSE, so its cool-off and the
        // `hidden-session labels:… created` line are unchanged.
        let slot = format!("labels:{}", owner.label().unwrap_or_default());
        if !self.inner.state.lock().summarizer_busy.insert(slot.clone()) {
            return; // the pass in flight will cover these at the turn's end
        }
        self.rewrite_run_labels_serial(owner, key, runs, slot.clone())
            .await;
        self.inner.state.lock().summarizer_busy.remove(&slot);
    }

    pub(crate) async fn rewrite_run_labels_serial(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        runs: Vec<(String, String, Vec<String>)>,
        slot: String,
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
                .map(|(_, t, tools)| (t.clone(), tools.clone()))
                .collect::<Vec<_>>(),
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
        let mut applied = Vec::new();
        for (n, label) in crate::summarize::parse_labels(&text) {
            if let Some((id, _, _)) = runs.get(n - 1) {
                store.set_run_summary(id, &label);
                applied.push(id.clone());
            }
        }
        // Remember what carries a model label so a later pass of the same turn
        // does not ask for it again.
        {
            let mut state = self.inner.state.lock();
            for id in applied {
                state.labeled_runs.insert(id);
            }
        }
    }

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
            if let Ok(reply) =
                crate::session::request(owner.as_ref(), "session/set_config_option", params).await
            {
                let options = crate::session::parse_config_options(&reply);
                core.on_config_reply(options);
                core.refresh_stamp(&key, false);
            } else {
                // A config pick that never lands cannot be silent: the toggle
                // would just keep showing the old value and the user has no
                // way to tell "slow" from "refused" (roam provider switching
                // silently no-oped forever). Emit an advisory — NOT
                // ConnectionStatus::Error — so the status line explains it
                // while the connection stays up.
                core.alert(format!(
                    "{config_id} change didn't reach the session ({key})"
                ));
            }
        });
    }
}
