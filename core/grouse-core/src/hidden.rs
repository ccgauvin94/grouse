// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hidden side channels: My Day/file host sessions, file ingest, advisor and label summarizers.
//! The facade, records and shared state stay in `lib.rs`; this module
//! contributes inherent `impl Core` methods only. Behaviour is unchanged.

use super::*;

/// The operator model-pin keys a hidden purpose honours (provider key, model key,
/// log word), or `None` for a side channel that follows the server's default.
fn hidden_pin_keys(purpose: &str) -> Option<(&'static str, &'static str, &'static str)> {
    if purpose.starts_with("advisor") {
        Some((ADVISOR_PROVIDER_KEY, ADVISOR_MODEL_KEY, "advisor"))
    } else if purpose.starts_with("labels") {
        Some((LABEL_PROVIDER_KEY, LABEL_MODEL_KEY, "labels"))
    } else {
        None
    }
}

/// A recorded pin, readable in the turn log: "provider · model", or the unset state.
fn pin_label(pin: Option<&(Option<String>, Option<String>)>) -> String {
    match pin {
        Some((provider, model)) if provider.is_some() || model.is_some() => format!(
            "{} · {}",
            provider.as_deref().unwrap_or("(any)"),
            model.as_deref().unwrap_or("(any)"),
        ),
        _ => "server default".to_string(),
    }
}

/// The model a label pass should use, when it has an opinion: the operator's
/// `GROUSE_LABEL_PROVIDER` / `GROUSE_LABEL_MODEL` override when either is set,
/// else the chat's own `(provider, model)`.
///
/// `None` means NO OPINION — no operator pin AND the chat's model is not known
/// to this process yet. That is NOT the same as `(None, None)` ("server
/// default"): treating an unknown chat model as a change to the server default
/// re-pinned a cached hidden session and minted a fresh goose agent for nothing
/// (gh#111 turn log: `labels pin changed (opencode_go · deepseek-v4.1-flash ->
/// server default) — minting a fresh one` on every pass before the chat's
/// config options had been reported).
fn label_model_pin(
    pin_provider: Option<String>,
    pin_model: Option<String>,
    chat: Option<(Option<String>, Option<String>)>,
) -> Option<(Option<String>, Option<String>)> {
    if pin_provider.is_some() || pin_model.is_some() {
        return Some((pin_provider, pin_model));
    }
    chat.filter(|(provider, model)| provider.is_some() || model.is_some())
}

/// True when a prompt is the Grouse-local `/advisor` slash command: one text
/// block that is just `/advisor` (trimmed, case-insensitive). The core
/// intercepts it before the wire and reviews the last completed turn.
pub(crate) fn is_advisor_command(prompt: &Prompt) -> bool {
    if prompt.blocks.len() != 1 {
        return false;
    }
    match &prompt.blocks[0] {
        PromptBlock::Text { text } => text.trim().eq_ignore_ascii_case("/advisor"),
        _ => false,
    }
}

/// Whether a tool call is a read-only lookup (web search / fetch) rather than
/// work the advisor should review. A turn that only looked something up has no
/// change or reasoning path to critique.
fn is_lookup_tool(title: &str) -> bool {
    let name = title
        .split(" · ")
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    name.contains("search") || name.contains("web_fetch") || name.contains("kagi_fetch")
}

/// How many times a stranded review is re-exported (every 3 s) before giving up.
const ADVISOR_RESYNC_MAX_ATTEMPTS: u8 = 40;
const ADVISOR_RESYNC_DELAY_SECS: u64 = 3;

/// Pull the review's answer out of `_goose/unstable/session/export`'s reply. The
/// export is the full goose `Session` as JSON; `conversation` is the message array,
/// and the answer is the last assistant message carrying text (earlier assistant
/// messages are thinking / tool-call steps). `None` means the server has no final
/// reply yet (still running, or cancelled with nothing written).
fn advisor_reply_from_export(reply: &Value) -> Option<String> {
    let data = reply.get("data")?.as_str()?;
    let session: Value = serde_json::from_str(data).ok()?;
    let messages = session.get("conversation")?.as_array()?;
    for msg in messages.iter().rev() {
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let mut text = String::new();
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(t) = block.get("text").and_then(Value::as_str) {
                        text.push_str(t);
                    }
                }
            }
        }
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    None
}

/// Hidden file hosts are scoped to the fingerprinted endpoint and target
/// session, not merely to a reusable peer label. Two peer sessions can have
/// different cwds; sharing a host would run the second session's tool call in
/// the first session's directory. Re-pointing a label also cannot inherit the
/// previous machine's hidden session id.
pub(crate) fn file_host_key(owner: &dyn crate::session::ChatEndpoint, target: &str) -> String {
    let endpoint = owner.endpoint_identity();
    format!("{endpoint}:{target}")
}

impl Core {
    /// Apply a successful working-directory rewrite to hidden-host state. The
    /// old host may be rooted at the old cwd, so discard every file host and
    /// its backoff entry; the next call resolves the target's new cwd.
    pub(crate) fn on_working_dir_updated(&self, session_id: &str, cwd: &str) {
        if session_id.starts_with(crate::session::ROAM_PREFIX) {
            if let Some(peer) = self.peer_for_session(session_id) {
                peer.update_session_cwd(session_id, cwd);
            }
        } else {
            self.inner
                .state
                .lock()
                .session_cwds
                .insert(session_id.to_string(), cwd.to_string());
        }
        self.inner.file_sessions.lock().clear();
        {
            let mut state = self.inner.state.lock();
            let hidden_ids: HashSet<String> = state
                .summarizer_sessions
                .values()
                .map(|(hidden, _, _)| hidden.clone())
                .collect();
            state.summarizer_sessions.clear();
            state.summarizer_pins.clear();
            state.summarizer_ids.retain(|id| !hidden_ids.contains(id));
            state
                .hidden_backoff
                .retain(|purpose, _| !purpose.starts_with("file:"));
        }
    }

    // -- My Day plumbing (`tasks.rs` holds the pure half) --------------------

    /// The hidden session the task calls run on, created on first use.
    ///
    /// Hidden so it never enters a session list, and `auto` because goose
    /// refuses app tool calls in every other mode. Nothing is ever prompted on
    /// it — it exists to host deterministic tool calls, so its context stays
    /// empty — which is why trading its mode away costs nothing.
    /// The canonical extension object for a file host, taken from the chat's
    /// own lease rather than the server's global defaults.
    async fn file_extension(
        owner: &dyn crate::session::ChatEndpoint,
        target: &str,
    ) -> Result<Value, String> {
        let wire = owner.wire_id(target);
        let reply = crate::session::request(
            owner,
            "_goose/unstable/session/extensions/list",
            json!({ "sessionId": wire }),
        )
        .await
        .map_err(|error| format!("cannot read chat extensions for file download: {error}"))?;
        let entries = reply
            .get("extensions")
            .and_then(Value::as_array)
            .ok_or_else(|| "chat extension list returned no extensions".to_string())?;
        crate::grouse_tools::canonical_extension(entries).ok_or_else(|| {
            "canonical grouse-tools extension is not enabled for this chat".to_string()
        })
    }

    const FILE_ENDPOINT_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    /// File host sessions need a live Goose endpoint, but a Roam peer can be in
    /// `Syncing` while a replay is catching up. Wait for that short transition
    /// instead of misreporting it as a missing capability. Plain ACP and an
    /// explicitly closed endpoint still fail without waiting or sending an RPC.
    async fn wait_for_file_endpoint(
        owner: &Arc<dyn crate::session::ChatEndpoint>,
    ) -> Result<(), String> {
        if !owner.supports_goose() {
            return Err("grouse-tools requires a Goose-compatible endpoint".to_string());
        }
        let deadline = tokio::time::Instant::now() + Self::FILE_ENDPOINT_READY_TIMEOUT;
        while !owner.is_ready() {
            if owner.is_closing() || tokio::time::Instant::now() >= deadline {
                return Err("grouse-tools endpoint is not ready; retry the file operation".to_string());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// The hidden session a file fetch runs on for `owner`'s endpoint.
    ///
    /// Like the My Day task session, this is hidden and in auto mode because
    /// goose refuses a client-initiated `tools/call` on any session whose mode
    /// is not auto — with a message that reads like a permissions problem
    /// ("app tool calls require auto mode"). Its extension set is pinned to the
    /// chat's canonical `grouse-tools` extension instead of inheriting the
    /// server's global defaults. A download is not part of the conversation, so
    /// it must not borrow the conversation's mode.
    pub(crate) async fn file_wire(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        target: &str,
    ) -> Result<String, String> {
        let key = file_host_key(owner.as_ref(), target);
        let hidden_generation = self
            .inner
            .hidden_generation
            .load(std::sync::atomic::Ordering::SeqCst);
        if let Err(error) = Self::wait_for_file_endpoint(owner).await {
            self.inner.file_sessions.lock().remove(&key);
            return Err(error);
        }
        // Resolve the target cwd BEFORE consulting the cache. A host created
        // for an older cwd is not reusable merely because the session id and
        // endpoint are unchanged.
        let cwd = if owner.label().is_some() {
            // The target, not whichever chat happens to be active, owns this
            // cwd. session/load/new must never inherit another chat's path.
            owner.session_cwd(target).unwrap_or_default()
        } else {
            // Main sessions can have different cwds too. Resolve the target's
            // metadata/probe without falling back to the configured directory.
            self.resolve_cwd_for_hidden(target)
        };
        let purpose = format!("file:{key}");
        if cwd.is_empty() {
            self.hidden_failed(&purpose);
            return Err("no known working directory for this endpoint".to_string());
        }
        let cached = { self.inner.file_sessions.lock().get(&key).cloned() };
        if let Some((wire, cached_cwd)) = cached {
            if cached_cwd == cwd {
                return Ok(wire);
            }
            self.inner.file_sessions.lock().remove(&key);
        }
        if !self.hidden_ready(&purpose) {
            return Err("the file host session failed moments ago; retrying shortly".to_string());
        }
        let extension = match Self::file_extension(owner.as_ref(), target).await {
            Ok(extension) => extension,
            Err(error) => {
                self.inner.file_sessions.lock().remove(&key);
                self.hidden_failed(&purpose);
                return Err(error);
            }
        };
        let reply = match crate::session::request(
            owner.as_ref(),
            "session/new",
            crate::tasks::file_session_params(&cwd, extension),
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
        if self
            .inner
            .hidden_generation
            .load(std::sync::atomic::Ordering::SeqCst)
            != hidden_generation
        {
            return Err("the endpoint changed while the file host was being created".to_string());
        }
        self.inner
            .file_sessions
            .lock()
            .insert(key, (wire.clone(), cwd));
        self.hidden_created(&purpose);
        Ok(wire)
    }

    /// One `on_hidden_work` announcement (gh#121): the count of `kind`'s busy slots
    /// after a change, DERIVED from `summarizer_busy` rather than kept as a separate
    /// counter — the busy set is the same thing that serialises the passes, so the
    /// count cannot drift from it (a dropped release could otherwise leave a phone
    /// holding a wake lock for the life of the process). An entry is dropped at 0,
    /// so `Core::hidden_work()` is `{}` exactly when nothing is running.
    pub(crate) fn announce_hidden_work(&self, kind: &str) {
        let prefix = format!("{kind}:");
        let count = {
            let mut state = self.inner.state.lock();
            let count = state
                .summarizer_busy
                .iter()
                .filter(|slot| slot.starts_with(&prefix))
                .count() as i32;
            if count > 0 {
                state.hidden_work.insert(kind.to_string(), count);
            } else {
                state.hidden_work.remove(kind);
            }
            count
        };
        self.inner.listener.on_hidden_work(kind.to_string(), count);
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
        if !conn.is_ready() || !conn.supports_goose() {
            *self.inner.tasks_session.lock() = None;
            return Err("grouse-tools requires a Goose-compatible endpoint".to_string());
        }
        let gen = self.inner.state.lock().conn_gen;
        if let Some((cached_gen, wire)) = self.inner.tasks_session.lock().clone() {
            if cached_gen == gen {
                return Ok((conn, wire));
            }
            // A hidden id from an earlier main endpoint must never be combined
            // with the new connection, even when both servers reuse session ids.
            *self.inner.tasks_session.lock() = None;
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
        if self.inner.state.lock().conn_gen != gen {
            return Err("the main endpoint changed while the task host was being created".to_string());
        }
        *self.inner.tasks_session.lock() = Some((gen, wire.clone()));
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
        target: &str,
        build: F,
    ) -> Result<Value, String> {
        if !self.grouse_tools_wanted() {
            return Err("grouse-tools is disabled in Grouse settings".to_string());
        }
        Self::wait_for_file_endpoint(owner).await?;
        let host_key = file_host_key(owner.as_ref(), target);
        let drop_wire = || {
            self.inner.file_sessions.lock().remove(&host_key);
        };
        let wire = match self.file_wire(owner, target).await {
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
    /// a roam chat lives on that peer's filesystem, and `grouse-tools__attachment_read`
    /// has to run there.
    pub(crate) async fn download_one(
        &self,
        display: &str,
        path: &str,
        name: &str,
        sha256: &str,
    ) -> Result<(PathBuf, u64), String> {
        if !self.grouse_tools_wanted() {
            return Err("grouse-tools is disabled in Grouse settings".to_string());
        }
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
        let host_key = file_host_key(owner.as_ref(), display);
        if let Err(error) = Self::wait_for_file_endpoint(&owner).await {
            self.inner.file_sessions.lock().remove(&host_key);
            return Err(error);
        }
        // Deterministic calls run on the endpoint's hidden session, not the chat's
        // (see `file_wire`): the chat may be in approve mode, which refuses them.
        let wire = match self.file_wire(&owner, display).await {
            Ok(wire) => wire,
            Err(e) => {
                self.inner.file_sessions.lock().remove(&host_key);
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
                self.inner.file_sessions.lock().remove(&host_key);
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
        target: &str,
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
            .attachment_call(owner, target, |wire| {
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
            self.attachment_call(owner, target, |wire| {
                crate::attachments::chunk_params(wire, &upload_id, offset, &data)
            })
            .await?;
        }

        let committed = self
            .attachment_call(owner, target, |wire| {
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
        // GATE — only turns that did reviewable work get an automatic review. A
        // prose-only turn has no tool calls to inspect, and a turn whose only tools
        // were web searches/fetches was reading, not changing anything. (2026-12-23;
        // this replaces the earlier "every turn" rule, which reviewed prose turns
        // too because a dev chat of prose turns then produced no review at all.)
        // The manual `/advisor` command bypasses this gate.
        let calls = self.store_for(&key).run_calls(&run_ids);
        let reviewable = calls.iter().any(|call| !is_lookup_tool(&call.title));
        // A declined review is SILENT to the reader, which is right — but it left no
        // way to tell "declined at a gate" from "ran and answered nothing material",
        // and the gates live in different pieces of client state. One line in the
        // turn log whenever the switch is ON is the whole diagnostic: a dev chat
        // with `dev=false` is a mode the client never learned, `runs=0` a turn with
        // no tool calls, `reviewable=false` lookups only.
        if enabled {
            self.note(format!(
                "advisor {key}: dev={is_dev} runs={} calls={} reviewable={} {}",
                run_ids.len(),
                calls.len(),
                reviewable,
                if is_dev && reviewable && !snapshot.followup {
                    "reviewing"
                } else {
                    "skipped"
                }
            ));
        }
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
        if !enabled || !is_dev || !reviewable {
            return;
        }
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            core.review_turn(owner, key, run_ids, snapshot).await;
        });
    }

    /// The Grouse-local `/advisor` slash command: review the LAST completed turn
    /// on demand, bypassing the automatic gates (prose-only, lookup-only,
    /// follow-up). The reader asked for it.
    ///
    /// Called from the send paths BEFORE `supersede_advisor`, so the command
    /// neither reaches goose nor cancels the review it is requesting.
    pub(crate) fn run_manual_advisor_review(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
    ) {
        if !self.features() {
            return;
        }
        let (enabled, current_epoch, snapshot) = {
            let state = self.inner.state.lock();
            (
                state.advisor,
                state.advisor_epoch.get(key).copied().unwrap_or(0),
                state.last_turn_review.get(key).cloned(),
            )
        };
        let Some(mut snapshot) = snapshot else {
            self.note(format!("advisor {key}: /advisor — no completed turn to review yet"));
            return;
        };
        if !enabled {
            self.note(format!("advisor {key}: /advisor — the advisor switch is off"));
            return;
        }
        // A prompt sent AFTER this command still supersedes the review (the
        // send path bumps the epoch); earlier turns do not.
        snapshot.epoch = current_epoch;
        let run_ids = snapshot.runs.clone();
        self.note(format!(
            "advisor {key}: /advisor — reviewing the last turn ({} runs)",
            run_ids.len()
        ));
        let owner = owner.clone();
        let key = key.to_string();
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
        // gh#121: announce the hidden work. The review runs AFTER the visible turn
        // ended, so a client that holds the phone only for in-flight turns has already
        // released its foreground service and wake lock by now — and a sleeping phone
        // cancels the review on the wire. The count is per KIND so a second review
        // stacked on the same endpoint is not double-released.
        self.announce_hidden_work("advisor");
        // Release on EVERY exit, including an unwind. This used to be a plain
        // `remove` after the await, so one panic here left the slot held for the life
        // of the process: every later review on that endpoint returned at this `if`
        // and said nothing at all (2026-11-30 — the review "never ran" while the
        // trigger kept logging `reviewing`).
        struct ReleaseSlot(crate::Core, String);
        impl Drop for ReleaseSlot {
            fn drop(&mut self) {
                self.0.inner.state.lock().summarizer_busy.remove(&self.1);
                self.0.announce_hidden_work("advisor");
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
                state.summarizer_pins.remove(&slot);
                state.summarizer_replies.remove(&hidden);
            }
        }
        let raw = text.trim().to_string();
        if sent_err.is_some() || truncated_err.is_some() {
            if raw.is_empty() {
                // The reply may already be stored on the hidden session even though the
                // client lost the wire before reading it (phone asleep, Roam blip). Keep
                // the hidden session's id and fetch the reply when the endpoint is ready
                // again, instead of throwing the review away.
                self.inner.state.lock().advisor_pending.insert(
                    key.clone(),
                    PendingAdvisorReview {
                        wire: wire.clone(),
                        epoch,
                        attempts: 0,
                    },
                );
                self.note(format!(
                    "advisor {key}: prompt={sent_err:?} truncate={truncated_err:?} — reply not \
                     received; will resync the hidden session when the link is back"
                ));
                self.hidden_failed(&purpose);
                return;
            }
            // The reply text already streamed in full before the failure: the review is
            // good even though the response or the truncate did not make it back. Use it.
            self.note(format!(
                "advisor {key}: prompt={sent_err:?} truncate={truncated_err:?} — using the \
                 streamed reply"
            ));
        }
        self.deliver_advisor_reply(&key, &raw, epoch);
    }

    /// Turn a review's raw reply into notes (or silence), emit them and queue the
    /// follow-up. Shared by the normal path and the post-fact resync below.
    pub(crate) fn deliver_advisor_reply(&self, key: &str, raw: &str, epoch: u64) {
        let raw = raw.trim().to_string();
        // The reader has moved on: a prompt sent since this turn sealed makes
        // these notes advice about a conversation that no longer exists. In one
        // measured dev chat every follow-up (84 of 84) landed as a second user
        // message immediately before the reader's own, and the agent spent the
        // turn telling them so. Drop it here, before it becomes a row.
        if !self.advisor_epoch_current(key, epoch) {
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
            self.store_for(key).push_advisor_note(&note.severity, &note.text);
        }
        // …and into the cache, or the next repaint from cache is the last time the
        // reader sees them: a note is not in the server's transcript and the turn-end
        // save ran before this review. Freshness is left exactly as the turn decided.
        self.save_cache_keeping_stamp(key);
        // The listener event stays for clients that want the batch (and for the log); the notes
        // are also what the agent answers, in one follow-up turn of its own.
        self.inner.listener.on_advisor_report(key.to_string(), wire.clone());
        self.queue_advisor_notes(key, &wire);
        self.maybe_follow_up(key);
    }

    /// Retry every review whose reply was stranded on the server by a dropped wire.
    /// Called when an endpoint turns Ready and on a short timer while the server may
    /// still be finishing the review.
    pub(crate) fn retry_pending_advisor_reviews(&self) {
        let keys: Vec<String> = {
            let state = self.inner.state.lock();
            if state.advisor_pending.is_empty() {
                return;
            }
            state.advisor_pending.keys().cloned().collect()
        };
        for key in keys {
            let Some(owner) = self.owner_for(&key) else {
                continue;
            };
            if !owner.accepts_prompt() {
                continue;
            }
            let pending = self.inner.state.lock().advisor_pending.remove(&key);
            let Some(pending) = pending else {
                continue;
            };
            let core = self.clone();
            crate::roam::runtime().spawn(async move {
                core.recover_advisor_review(owner, key, pending).await;
            });
        }
    }

    /// Fetch a stranded review's stored reply from the endpoint's hidden session and
    /// deliver it as if it had arrived live. The hidden session is still empty-prone:
    /// it is truncated after the export so its context cannot grow.
    pub(crate) async fn recover_advisor_review(
        &self,
        owner: Arc<dyn crate::session::ChatEndpoint>,
        key: String,
        pending: PendingAdvisorReview,
    ) {
        if !self.advisor_epoch_current(&key, pending.epoch) {
            self.note(format!(
                "advisor {key}: superseded while offline — dropped the pending review"
            ));
            let _ = crate::session::request(
                owner.as_ref(),
                "_goose/unstable/session/conversation/truncate",
                json!({ "sessionId": &pending.wire, "truncateFrom": 0 }),
            )
            .await;
            return;
        }
        let exported = crate::session::request(
            owner.as_ref(),
            "_goose/unstable/session/export",
            json!({ "sessionId": &pending.wire, "format": "json" }),
        )
        .await;
        match exported {
            Ok(reply) => {
                if let Some(raw) = advisor_reply_from_export(&reply) {
                    let truncated_err = crate::session::request(
                        owner.as_ref(),
                        "_goose/unstable/session/conversation/truncate",
                        json!({ "sessionId": &pending.wire, "truncateFrom": 0 }),
                    )
                    .await
                    .err()
                    .map(|error| error.to_string());
                    if let Some(error) = truncated_err {
                        self.note(format!(
                            "advisor {key}: resync truncate failed ({error}) — notes kept anyway"
                        ));
                    }
                    self.note(format!(
                        "advisor {key}: resynced the review reply from the hidden session"
                    ));
                    self.deliver_advisor_reply(&key, &raw, pending.epoch);
                    return;
                }
                // The server may still be running the review. Try again shortly,
                // bounded so a cancelled run with no reply cannot loop forever.
                if pending.attempts < ADVISOR_RESYNC_MAX_ATTEMPTS {
                    let next = PendingAdvisorReview {
                        attempts: pending.attempts + 1,
                        ..pending
                    };
                    self.inner
                        .state
                        .lock()
                        .advisor_pending
                        .entry(key.clone())
                        .or_insert(next);
                    self.schedule_advisor_resync();
                } else {
                    self.note(format!(
                        "advisor {key}: resync saw no final reply after {} tries — giving up",
                        ADVISOR_RESYNC_MAX_ATTEMPTS
                    ));
                    let _ = crate::session::request(
                        owner.as_ref(),
                        "_goose/unstable/session/conversation/truncate",
                        json!({ "sessionId": &pending.wire, "truncateFrom": 0 }),
                    )
                    .await;
                }
            }
            Err(error) => {
                self.note(format!(
                    "advisor {key}: resync export failed ({error}) — retrying"
                ));
                let next = PendingAdvisorReview {
                    attempts: pending.attempts + 1,
                    ..pending
                };
                if pending.attempts < ADVISOR_RESYNC_MAX_ATTEMPTS {
                    self.inner
                        .state
                        .lock()
                        .advisor_pending
                        .entry(key.clone())
                        .or_insert(next);
                    self.schedule_advisor_resync();
                } else {
                    self.note(format!(
                        "advisor {key}: resync export kept failing — giving up"
                    ));
                }
            }
        }
    }

    fn schedule_advisor_resync(&self) {
        let core = self.clone();
        crate::roam::runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(ADVISOR_RESYNC_DELAY_SECS)).await;
            core.retry_pending_advisor_reviews();
        });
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

    /// Pin the operator's advisor model on a hidden session, if the server
    /// advertises one (see [`ADVISOR_MODEL_KEY`]). Returns the pair that was
    /// applied so the cache can tell when the server config changes later.
    ///
    /// Best effort, and LOUD on refusal — unlike the review itself. A review that fails
    /// is nobody's problem, but an env var that names a model the provider does not serve
    /// would otherwise make the advisor silently never work again (the cool-off then
    /// stops even the retries that would have shown it).
    pub(crate) async fn pin_advisor_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
    ) -> (Option<String>, Option<String>) {
        self.pin_model(owner, wire, ADVISOR_PROVIDER_KEY, ADVISOR_MODEL_KEY, "advisor")
            .await
    }

    /// Pin the label summarizer's model on its hidden session: the operator's
    /// `GROUSE_LABEL_PROVIDER` / `GROUSE_LABEL_MODEL` override when either is
    /// set, else the CHAT's own provider/model.
    ///
    /// Following the chat is the default on purpose: a hidden session minted
    /// with bare `session/new` gets the server default provider/model, which is
    /// not the chat's picker whenever the user chose another model. The operator
    /// keys stay as an override for something cheaper/faster than the chat.
    pub(crate) async fn pin_label_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
        wire: &str,
        mint_reply: &Value,
    ) -> (Option<String>, Option<String>) {
        let provider = self.read_config(owner, LABEL_PROVIDER_KEY).await;
        let model = self.read_config(owner, LABEL_MODEL_KEY).await;
        let (provider, model) = self
            .desired_pin("labels", key, provider, model)
            .unwrap_or((None, None));
        self.note(format!(
            "labels model pin: provider={} model={}",
            provider.as_deref().unwrap_or("(server default)"),
            model.as_deref().unwrap_or("(server default)"),
        ));
        let pin_reply =
            self.apply_model_pin(owner, wire, provider.as_deref(), model.as_deref(), "labels")
                .await;
        // A label is a few words: a reasoning model that spends its budget
        // thinking answers with an empty string (measured on Qwen4-35B-A3B:
        // thinking on + a small cap -> ""), and even when it does answer the
        // thinking is pure latency. Turn effort off when the session offers
        // it; a model that does not is simply left alone.
        let mut replies = vec![mint_reply];
        if let Some(reply) = pin_reply.as_ref() {
            replies.push(reply);
        }
        let _ = self.apply_label_thinking_off(owner, wire, &replies).await;
        (provider, model)
    }

    async fn pin_model(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
        provider_key: &str,
        model_key: &str,
        what: &str,
    ) -> (Option<String>, Option<String>) {
        let provider = self.read_config(owner, provider_key).await;
        let model = self.read_config(owner, model_key).await;
        self.note(format!(
            "{what} model pin: provider={} model={}",
            provider.as_deref().unwrap_or("(server default)"),
            model.as_deref().unwrap_or("(server default)"),
        ));
        let _ = self
            .apply_model_pin(owner, wire, provider.as_deref(), model.as_deref(), what)
            .await;
        (provider, model)
    }

    /// The model pin a hidden purpose should carry for `key`: the advisor only
    /// takes the operator's server-config keys (unset = server default), while
    /// the label summarizer falls back to the chat's own provider/model
    /// ([`label_model_pin`]). `None` = no opinion (labels only, when neither
    /// the operator pin nor the chat's model is known): leave the applied pin
    /// as it is rather than re-pinning to the server default.
    pub(crate) fn desired_pin(
        &self,
        purpose: &str,
        key: &str,
        provider: Option<String>,
        model: Option<String>,
    ) -> Option<(Option<String>, Option<String>)> {
        if purpose.starts_with("labels") {
            label_model_pin(provider, model, self.session_model(key))
        } else {
            Some((provider, model))
        }
    }

    /// Apply a provider/model pair with `session/set_config_option`, best effort
    /// and LOUD on refusal — unlike the review itself. A review that fails is
    /// nobody's problem, but an env var that names a model the provider does not
    /// serve would otherwise make the advisor silently never work again (the
    /// cool-off then stops even the retries that would have shown it).
    ///
    /// Returns the last reply when every call landed (it may carry the new
    /// `configOptions`), `None` when any call was refused (each is logged).
    async fn apply_model_pin(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
        provider: Option<&str>,
        model: Option<&str>,
        what: &str,
    ) -> Option<Value> {
        let mut last = None;
        let mut ok = true;
        for params in crate::advisor::model_pin_params(wire, provider, model) {
            match crate::session::request(owner.as_ref(), "session/set_config_option", params.clone())
                .await
            {
                Ok(reply) => last = Some(reply),
                Err(error) => {
                    ok = false;
                    eprintln!(
                        "grouse-core: {what} model pin refused ({}) — {}",
                        params.get("configId").and_then(Value::as_str).unwrap_or("?"),
                        error
                    );
                }
            }
        }
        if ok {
            Some(last.unwrap_or(Value::Null))
        } else {
            None
        }
    }

    /// Turn the label session's thinking effort off when the config options
    /// advertise an `off` choice for it (a model that does not is simply left
    /// alone). `replies` are searched in order, later ones overriding earlier:
    /// the mint reply carries the full option list, a `set_config_option` reply
    /// the post-pin one.
    async fn apply_label_thinking_off(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        wire: &str,
        replies: &[&Value],
    ) -> Option<Value> {
        let mut effort = None;
        for reply in replies {
            for option in crate::session::parse_config_options(reply) {
                if option.id == "thinking_effort" {
                    effort = Some(option);
                }
            }
        }
        let effort = effort?;
        if effort.value == "off" {
            return None;
        }
        let offers_off = effort.choices.is_empty()
            || effort.choices.iter().any(|choice| choice.value == "off");
        if !offers_off {
            return None;
        }
        crate::session::request(
            owner.as_ref(),
            "session/set_config_option",
            json!({ "sessionId": wire, "configId": "thinking_effort", "value": "off" }),
        )
        .await
        .ok()
    }

    /// A config read that keeps "absent" and "could not ask" apart. The cached
    /// hidden-session pin is only compared when BOTH reads answered; a dead link
    /// must not look like an empty pin and cost the session a needless remint.
    async fn read_pin_config(
        &self,
        owner: &Arc<dyn crate::session::ChatEndpoint>,
        key: &str,
    ) -> Option<Option<String>> {
        let reply = crate::session::request(
            owner.as_ref(),
            "_goose/unstable/config/read",
            json!({ "key": key, "isSecret": false }),
        )
        .await
        .ok()?;
        Some(
            reply
                .get("value")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        )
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
        if !owner.is_ready() || !owner.supports_goose() {
            self.inner.state.lock().summarizer_sessions.remove(slot);
            return None;
        }
        let cwd = owner
            .session_cwd(key)
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or_else(|| {
                if owner.label().is_none() {
                    self.resolve_cwd_for_hidden(key)
                } else {
                    String::new()
                }
            });
        let cached = self
            .inner
            .state
            .lock()
            .summarizer_sessions
            .get(slot)
            .cloned();
        if let Some((hidden, _, cached_cwd)) = &cached {
            if cached_cwd != &cwd {
                let mut state = self.inner.state.lock();
                state.summarizer_sessions.remove(slot);
                state.summarizer_pins.remove(slot);
                state.summarizer_ids.remove(hidden);
            }
        }
        let cached = cached.filter(|(_, _, cached_cwd)| cached_cwd == &cwd);
        if let Some((hidden, wire, _)) = cached {
            let Some(keys) = hidden_pin_keys(purpose) else {
                return Some((hidden, wire));
            };
            let (provider_key, model_key, what) = keys;
            // The pin lives on the server SESSION (the hidden one) once applied, so a
            // cached session kept the model it was minted with. Re-read the operator's
            // keys before every review: clearing or changing the Advisor model on a box
            // (the per-endpoint row on a phone, say) has to reach the next review, not
            // wait for the session to be minted again — which in normal use never
            // happens, because a successful review truncates and reuses it.
            let (Some(provider), Some(model)) = (
                self.read_pin_config(owner, provider_key).await,
                self.read_pin_config(owner, model_key).await,
            ) else {
                // Could not ask (link down, mid-reconnect): leave the cache alone; the
                // review itself will surface the dead link if it is still dead.
                return Some((hidden, wire));
            };
            let Some(desired) = self.desired_pin(purpose, key, provider, model) else {
                // Labels only: no operator pin and the chat's model is not known
                // here yet. Keep the pin the hidden session already carries; a
                // remint to the server default would be a fresh goose agent for
                // nothing (gh#111).
                return Some((hidden, wire));
            };
            let applied = self
                .inner
                .state
                .lock()
                .summarizer_pins
                .get(slot)
                .cloned();
            if applied.as_ref() == Some(&desired) {
                return Some((hidden, wire));
            }
            // Labels follow the CHAT's own model, which can differ between two
            // passes on one endpoint (the user picked another model, or switched
            // to a chat with one). Re-apply it on the existing hidden session —
            // minting a fresh goose agent on every model change would be absurd.
            // A pin with nothing to apply (back to the server default) cannot be
            // expressed by set_config_option, so that still remints.
            if purpose.starts_with("labels") && (desired.0.is_some() || desired.1.is_some()) {
                if let Some(reply) = self
                    .apply_model_pin(
                        owner,
                        &wire,
                        desired.0.as_deref(),
                        desired.1.as_deref(),
                        what,
                    )
                    .await
                {
                    // A model switch can reset the effort choice; re-assert the
                    // label session's thinking-off when the reply names it.
                    if !crate::session::parse_config_options(&reply).is_empty() {
                        let _ = self.apply_label_thinking_off(owner, &wire, &[&reply]).await;
                    }
                    self.note(format!(
                        "hidden-session {purpose}: {what} pin changed ({} -> {}) — re-applied",
                        pin_label(applied.as_ref()),
                        pin_label(Some(&desired)),
                    ));
                    self.inner
                        .state
                        .lock()
                        .summarizer_pins
                        .insert(slot.to_string(), desired);
                    return Some((hidden, wire));
                }
            }
            self.note(format!(
                "hidden-session {purpose}: {what} pin changed ({} -> {}) — minting a fresh one",
                pin_label(applied.as_ref()),
                pin_label(Some(&desired)),
            ));
            let mut state = self.inner.state.lock();
            state.summarizer_sessions.remove(slot);
            state.summarizer_pins.remove(slot);
        }
        if !self.hidden_ready(purpose) {
            return None;
        }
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
            .insert(
                slot.to_string(),
                (hidden.clone(), wire.clone(), cwd.clone()),
            );
        self.hidden_created(purpose);
        // The advisor honours its OWN operator keys and never follows the chat's
        // model picker (a review is not the conversation). The label summarizer
        // follows the CHAT's model — the operator keys override it for a
        // cheaper/faster labeler — so a chip is written by the model the chat is
        // actually using.
        if purpose.starts_with("advisor") {
            let pin = self.pin_advisor_model(owner, &wire).await;
            self.inner
                .state
                .lock()
                .summarizer_pins
                .insert(slot.to_string(), pin);
        } else if purpose.starts_with("labels") {
            let pin = self.pin_label_model(owner, key, &wire, &reply).await;
            self.inner
                .state
                .lock()
                .summarizer_pins
                .insert(slot.to_string(), pin);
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
        if !owner.is_ready() || !owner.supports_goose() {
            return;
        }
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
            // gh#121: a label pass is hidden work too — announced on the busy edge so the
            // phone holds the process while the label call is on the wire.
            self.announce_hidden_work("labels");
            self.rewrite_run_labels_serial(
                owner.clone(),
                key.clone(),
                runs.clone(),
                slot.clone(),
                ask.clone(),
            )
            .await;
            self.inner.state.lock().summarizer_busy.remove(&slot);
            self.announce_hidden_work("labels");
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
        let boolean = core.is_boolean_config(&key, &config_id);
        crate::roam::runtime().spawn(async move {
            let mut params = json!({
                "sessionId": owner.wire_id(&session_id),
                "configId": config_id,
                "value": value.clone(),
            });
            if boolean {
                let parsed = match value.trim().to_ascii_lowercase().as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                };
                let Some(parsed) = parsed else {
                    core.alert(format!("{config_id} expects true or false"));
                    return;
                };
                params["type"] = Value::String("boolean".to_string());
                params["value"] = Value::Bool(parsed);
            }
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
                    if options.is_empty() {
                        // goose may answer a set_config_option with a bare
                        // null: the pick still landed, so remember it.
                        core.record_config_pick(&key, &config_id, &value);
                    } else {
                        // A reply belongs to the session that sent the write,
                        // not to whichever chat happens to be visible now.
                        // apply_config records it and repaints only when that
                        // session is still displayed.
                        core.apply_config(&key, options, false);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn canonical_extension_entry() -> Value {
        json!({
            "extensionKey": "grouse-tools",
            "extension": {
                "type": "mcp",
                "server": {"type": "http", "name": "grouse-tools", "uri": "http://127.0.0.1:8770/mcp"}
            }
        })
    }

    #[test]
    fn a_plain_endpoint_cannot_create_a_file_host_session() {
        struct PlainEndpoint;

        impl crate::session::ChatEndpoint for PlainEndpoint {
            fn request(
                &self,
                method: &str,
                _params: Value,
            ) -> futures::future::BoxFuture<'static, Result<Value, crate::spine::AcpError>> {
                panic!("plain endpoint received unexpected RPC {method}")
            }

            fn notify(
                &self,
                _method: &str,
                _params: Value,
            ) -> Result<(), crate::spine::AcpError> {
                Ok(())
            }

            fn wire_id(&self, display: &str) -> String {
                display.to_string()
            }

            fn accepts_prompt(&self) -> bool {
                true
            }

            fn label(&self) -> Option<String> {
                None
            }

            fn supports_goose(&self) -> bool {
                false
            }
        }

        let core = Core::new(
            Box::new(crate::session::hub::NullListener),
            std::env::temp_dir()
                .join(format!("grouse-plain-hidden-test-{}", std::process::id()))
                .to_string_lossy()
                .to_string(),
        );
        let owner: Arc<dyn crate::session::ChatEndpoint> = Arc::new(PlainEndpoint);
        let error = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "s1"))
            .expect_err("a plain endpoint must refuse the hidden host");
        assert!(error.contains("Goose-compatible endpoint"), "{error}");
    }

    #[test]
    fn file_endpoint_waits_for_sync_to_finish() {
        struct SyncEndpoint {
            ready: AtomicBool,
        }

        impl crate::session::ChatEndpoint for SyncEndpoint {
            fn request(
                &self,
                method: &str,
                _params: Value,
            ) -> futures::future::BoxFuture<'static, Result<Value, crate::spine::AcpError>> {
                panic!("readiness wait must not send RPC {method}")
            }

            fn notify(
                &self,
                _method: &str,
                _params: Value,
            ) -> Result<(), crate::spine::AcpError> {
                Ok(())
            }

            fn wire_id(&self, display: &str) -> String {
                display.to_string()
            }

            fn accepts_prompt(&self) -> bool {
                true
            }

            fn label(&self) -> Option<String> {
                None
            }

            fn supports_goose(&self) -> bool {
                true
            }

            fn is_ready(&self) -> bool {
                self.ready.load(Ordering::SeqCst)
            }
        }

        let endpoint = Arc::new(SyncEndpoint {
            ready: AtomicBool::new(false),
        });
        let owner: Arc<dyn crate::session::ChatEndpoint> = endpoint.clone();
        let ready = endpoint.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            ready.ready.store(true, Ordering::SeqCst);
        });
        crate::roam::runtime()
            .block_on(Core::wait_for_file_endpoint(&owner))
            .expect("a syncing Goose peer becomes ready instead of failing the fetch");
    }

    #[test]
    fn file_host_uses_the_target_peer_session_not_the_active_one() {
        struct PeerEndpoint {
            requests: parking_lot::Mutex<Vec<(String, Value)>>,
            label: Option<String>,
            cwds: parking_lot::Mutex<std::collections::HashMap<String, String>>,
        }

        impl crate::session::ChatEndpoint for PeerEndpoint {
            fn request(
                &self,
                method: &str,
                params: Value,
            ) -> futures::future::BoxFuture<'static, Result<Value, crate::spine::AcpError>> {
                self.requests.lock().push((method.to_string(), params.clone()));
                if method == "_goose/unstable/session/extensions/list" {
                    return Box::pin(async { Ok(json!({"extensions": [canonical_extension_entry()]})) });
                }
                if method == "session/new" {
                    let id = match params.get("cwd").and_then(Value::as_str) {
                        Some("/target") => "hidden-target",
                        Some("/a") => "hidden-a",
                        Some("/b") => "hidden-b",
                        Some("/new-target") => "hidden-new",
                        _ => "hidden-active",
                    };
                    return Box::pin(async move { Ok(json!({"sessionId": id})) });
                }
                assert_eq!(method, "session/set_mode");
                Box::pin(async { Ok(json!({})) })
            }

            fn notify(&self, _method: &str, _params: Value) -> Result<(), crate::spine::AcpError> {
                Ok(())
            }

            fn wire_id(&self, display: &str) -> String {
                display.to_string()
            }

            fn accepts_prompt(&self) -> bool {
                true
            }

            fn label(&self) -> Option<String> {
                self.label.clone()
            }

            fn supports_goose(&self) -> bool {
                true
            }

            fn is_ready(&self) -> bool {
                true
            }

            fn session_cwd(&self, display: &str) -> Option<String> {
                self.cwds.lock().get(display).cloned()
            }
        }

        let core = Core::new(
            Box::new(crate::session::hub::NullListener),
            std::env::temp_dir()
                .join(format!("grouse-target-hidden-test-{}", std::process::id()))
                .to_string_lossy()
                .to_string(),
        );
        let peer = Arc::new(PeerEndpoint {
            requests: parking_lot::Mutex::new(Vec::new()),
            label: Some("peer".to_string()),
            cwds: parking_lot::Mutex::new(std::collections::HashMap::from([
                ("roam:peer:active".to_string(), "/active".to_string()),
                ("roam:peer:target".to_string(), "/target".to_string()),
            ])),
        });
        let owner: Arc<dyn crate::session::ChatEndpoint> = peer.clone();
        let active_key = file_host_key(owner.as_ref(), "roam:peer:active");
        let target_key = file_host_key(owner.as_ref(), "roam:peer:target");
        core.inner
            .file_sessions
            .lock()
            .insert(
                active_key.clone(),
                ("hidden-active".to_string(), "/active".to_string()),
            );

        let wire = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "roam:peer:target"))
            .expect("target host creation");
        assert_eq!(wire, "hidden-target");
        let new = peer
            .requests
            .lock()
            .iter()
            .find(|(method, _)| method == "session/new")
            .expect("session/new request")
            .1
            .clone();
        assert_eq!(new.get("cwd").and_then(Value::as_str), Some("/target"));
        assert_eq!(
            new.pointer("/_meta/enabledExtensions/0/server/name")
                .and_then(Value::as_str),
            Some("grouse-tools")
        );
        assert!(!new.to_string().contains("Attachments"));
        let hosts = core.inner.file_sessions.lock();
        assert_eq!(
            hosts.get(&active_key).map(|(wire, _)| wire.as_str()),
            Some("hidden-active")
        );
        assert_eq!(
            hosts.get(&target_key).map(|(wire, _)| wire.as_str()),
            Some("hidden-target")
        );
        drop(hosts);

        // A cwd change visible through peer metadata is enough to invalidate
        // the cached host; no separate rewrite RPC is required.
        peer.cwds
            .lock()
            .insert("roam:peer:target".to_string(), "/new-target".to_string());
        let moved = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "roam:peer:target"))
            .expect("host after peer cwd change");
        assert_eq!(moved, "hidden-new");
        let hosts = core.inner.file_sessions.lock();
        assert_eq!(
            hosts.get(&target_key).map(|(wire, cwd)| (wire.as_str(), cwd.as_str())),
            Some(("hidden-new", "/new-target"))
        );
    }

    #[test]
    fn file_host_scopes_main_sessions_by_target_and_cwd() {
        struct MainEndpoint {
            requests: parking_lot::Mutex<Vec<(String, Value)>>,
        }

        impl crate::session::ChatEndpoint for MainEndpoint {
            fn request(
                &self,
                method: &str,
                params: Value,
            ) -> futures::future::BoxFuture<'static, Result<Value, crate::spine::AcpError>> {
                self.requests.lock().push((method.to_string(), params.clone()));
                if method == "_goose/unstable/session/extensions/list" {
                    return Box::pin(async { Ok(json!({"extensions": [canonical_extension_entry()]})) });
                }
                if method == "session/new" {
                    let id = match params.get("cwd").and_then(Value::as_str) {
                        Some("/a") => "hidden-a",
                        Some("/b") => "hidden-b",
                        _ => "hidden-wrong",
                    };
                    return Box::pin(async move { Ok(json!({"sessionId": id})) });
                }
                assert_eq!(method, "session/set_mode");
                Box::pin(async { Ok(json!({})) })
            }

            fn notify(&self, _method: &str, _params: Value) -> Result<(), crate::spine::AcpError> {
                Ok(())
            }

            fn wire_id(&self, display: &str) -> String {
                display.to_string()
            }

            fn accepts_prompt(&self) -> bool {
                true
            }

            fn label(&self) -> Option<String> {
                None
            }

            fn supports_goose(&self) -> bool {
                true
            }

            fn is_ready(&self) -> bool {
                true
            }
        }

        let core = Core::new(
            Box::new(crate::session::hub::NullListener),
            std::env::temp_dir()
                .join(format!("grouse-main-target-hidden-test-{}", std::process::id()))
                .to_string_lossy()
                .to_string(),
        );
        core.inner.state.lock().last_config = Some(ServerConfig {
            host: "main".to_string(),
            port: 1,
            secret_key: String::new(),
            use_tls: false,
            accept_invalid_certs: false,
            ca_cert_pem: None,
            cwd: "/configured/must-not-be-used".to_string(),
            auto_connect: false,
            client_id: "test".to_string(),
            initial_recipe_id: None,
            initial_project_id: None,
        });
        {
            let mut state = core.inner.state.lock();
            state.session_cwds.insert("main-a".to_string(), "/a".to_string());
            state.session_cwds.insert("main-b".to_string(), "/b".to_string());
        }
        let endpoint = Arc::new(MainEndpoint {
            requests: parking_lot::Mutex::new(Vec::new()),
        });
        let owner: Arc<dyn crate::session::ChatEndpoint> = endpoint.clone();

        let a = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "main-a"))
            .expect("first Main target host");
        let b = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "main-b"))
            .expect("second Main target host");
        assert_eq!((a.as_str(), b.as_str()), ("hidden-a", "hidden-b"));

        let requests = endpoint.requests.lock();
        let new = requests
            .iter()
            .find(|(method, _)| method == "session/new")
            .expect("session/new request")
            .1
            .clone();
        assert_eq!(
            new.pointer("/_meta/enabledExtensions/0/server/name")
                .and_then(Value::as_str),
            Some("grouse-tools")
        );
        let cwds: Vec<&str> = requests
            .iter()
            .filter(|(method, _)| method == "session/new")
            .map(|(_, params)| params.get("cwd").and_then(Value::as_str).unwrap_or_default())
            .collect();
        assert_eq!(cwds, vec!["/a", "/b"]);
        drop(requests);
        let hosts = core.inner.file_sessions.lock();
        assert_eq!(
            hosts.get("main:main-a").map(|(wire, _)| wire.as_str()),
            Some("hidden-a")
        );
        assert_eq!(
            hosts.get("main:main-b").map(|(wire, _)| wire.as_str()),
            Some("hidden-b")
        );
        assert!(!hosts.values().any(|(wire, _)| wire == "hidden-wrong"));
        drop(hosts);

        // Moving the SAME target invalidates its old host. The next call must
        // resolve /b and create a new host rather than reusing hidden-a.
        core.on_working_dir_updated("main-a", "/b");
        let moved = crate::roam::runtime()
            .block_on(core.file_wire(&owner, "main-a"))
            .expect("host after cwd rewrite");
        assert_eq!(moved, "hidden-b");
        let requests = endpoint.requests.lock();
        let cwds: Vec<&str> = requests
            .iter()
            .filter(|(method, _)| method == "session/new")
            .map(|(_, params)| params.get("cwd").and_then(Value::as_str).unwrap_or_default())
            .collect();
        assert_eq!(cwds, vec!["/a", "/b", "/b"]);
        drop(requests);
        let hosts = core.inner.file_sessions.lock();
        assert_eq!(
            hosts.get("main:main-a").map(|(wire, _)| wire.as_str()),
            Some("hidden-b")
        );
        assert!(!hosts.values().any(|(wire, _)| wire == "hidden-a"));
    }

    #[test]
    fn hidden_session_remints_when_target_cwd_changes() {
        struct Endpoint {
            requests: parking_lot::Mutex<Vec<(String, Value)>>,
            cwd: parking_lot::Mutex<Option<String>>,
        }
        impl crate::session::ChatEndpoint for Endpoint {
            fn request(
                &self,
                method: &str,
                params: Value,
            ) -> futures::future::BoxFuture<'static, Result<Value, crate::spine::AcpError>> {
                self.requests.lock().push((method.to_string(), params.clone()));
                if method == "session/new" {
                    return Box::pin(async { Ok(json!({"sessionId": "wire-new"})) });
                }
                assert_eq!(method, "session/set_mode");
                Box::pin(async { Ok(json!({})) })
            }
            fn notify(&self, _method: &str, _params: Value) -> Result<(), crate::spine::AcpError> {
                Ok(())
            }
            fn wire_id(&self, display: &str) -> String {
                display.to_string()
            }
            fn accepts_prompt(&self) -> bool {
                true
            }
            fn label(&self) -> Option<String> {
                None
            }
            fn supports_goose(&self) -> bool {
                true
            }
            fn is_ready(&self) -> bool {
                true
            }
            fn session_cwd(&self, _display: &str) -> Option<String> {
                self.cwd.lock().clone()
            }
        }

        let core = Core::new(
            Box::new(crate::session::hub::NullListener),
            std::env::temp_dir()
                .join(format!("grouse-summarizer-cwd-test-{}", std::process::id()))
                .to_string_lossy()
                .to_string(),
        );
        core.inner.state.lock().summarizer_sessions.insert(
            "slot".to_string(),
            ("hidden-old".to_string(), "wire-old".to_string(), "/old".to_string()),
        );
        core.inner
            .state
            .lock()
            .summarizer_ids
            .insert("hidden-old".to_string());
        let endpoint = Arc::new(Endpoint {
            requests: parking_lot::Mutex::new(Vec::new()),
            cwd: parking_lot::Mutex::new(Some("/new".to_string())),
        });
        let owner: Arc<dyn crate::session::ChatEndpoint> = endpoint.clone();

        let (hidden, wire) = crate::roam::runtime()
            .block_on(core.hidden_session(&owner, "key", "slot", "other"))
            .expect("remint at new cwd");
        assert_eq!((hidden.as_str(), wire.as_str()), ("wire-new", "wire-new"));
        let requests = endpoint.requests.lock();
        let new = requests
            .iter()
            .find(|(method, _)| method == "session/new")
            .expect("session/new after cwd change")
            .1
            .clone();
        assert_eq!(new.get("cwd").and_then(Value::as_str), Some("/new"));
        drop(requests);
        let state = core.inner.state.lock();
        assert!(!state.summarizer_ids.contains("hidden-old"));
        assert_eq!(
            state.summarizer_sessions.get("slot").map(|(hidden, _, cwd)| (hidden.as_str(), cwd.as_str())),
            Some(("wire-new", "/new"))
        );
        drop(state);

        // An unknown Main session must not inherit last_config.cwd either.
        *endpoint.cwd.lock() = None;
        core.inner.state.lock().last_config = Some(ServerConfig {
            host: "main".to_string(),
            port: 1,
            secret_key: String::new(),
            use_tls: false,
            accept_invalid_certs: false,
            ca_cert_pem: None,
            cwd: "/configured/wrong".to_string(),
            auto_connect: false,
            client_id: "test".to_string(),
            initial_recipe_id: None,
            initial_project_id: None,
        });
        let refused = crate::roam::runtime().block_on(
            core.hidden_session(&owner, "unknown-key", "unknown-slot", "other"),
        );
        assert!(refused.is_none());
        let requests = endpoint.requests.lock();
        assert_eq!(
            requests
                .iter()
                .filter(|(method, _)| method == "session/new")
                .count(),
            1,
            "an unknown cwd must not mint in the configured directory"
        );
    }

    #[test]
    fn only_the_model_pinned_purposes_have_pin_keys() {
        assert_eq!(
            hidden_pin_keys("advisor:roam:Phaethon"),
            Some((ADVISOR_PROVIDER_KEY, ADVISOR_MODEL_KEY, "advisor"))
        );
        assert_eq!(
            hidden_pin_keys("labels"),
            Some((LABEL_PROVIDER_KEY, LABEL_MODEL_KEY, "labels"))
        );
        assert_eq!(hidden_pin_keys("file:Phaethon"), None);
        assert_eq!(hidden_pin_keys("tasks"), None);
    }

    #[test]
    fn the_stored_review_reply_is_read_back_from_an_export() {
        let session = json!({
            "id": "hidden-1",
            "conversation": [
                {"role": "user", "content": [{"type": "text", "text": "You are the ADVISOR..."}]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "check"},
                    {"type": "toolRequest", "id": "t1", "toolCall": {
                        "status": "success", "value": {"name": "shell", "arguments": {}}
                    }}
                ]},
                {"role": "user", "content": [{"type": "text", "text": "tool result"}]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "done"},
                    {"type": "text", "text": "- [concern] first\n- [nit] second"}
                ]}
            ]
        });
        let reply = json!({ "data": serde_json::to_string_pretty(&session).unwrap() });
        assert_eq!(
            advisor_reply_from_export(&reply).as_deref(),
            Some("- [concern] first\n- [nit] second")
        );
    }

    #[test]
    fn an_export_without_a_final_reply_has_nothing_to_deliver() {
        let session = json!({
            "id": "hidden-1",
            "conversation": [
                {"role": "user", "content": [{"type": "text", "text": "You are the ADVISOR..."}]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "still working"},
                    {"type": "toolRequest", "id": "t1", "toolCall": {
                        "status": "success", "value": {"name": "shell", "arguments": {}}
                    }}
                ]}
            ]
        });
        let reply = json!({ "data": session.to_string() });
        assert_eq!(advisor_reply_from_export(&reply), None);
        assert_eq!(advisor_reply_from_export(&json!({})), None);
    }

    #[test]
    fn a_pin_label_spells_out_the_applied_pair_and_the_unset_state() {
        let pin = (Some("gauvin-id".to_string()), Some("Muse Glimmer 1.5".to_string()));
        assert_eq!(pin_label(Some(&pin)), "gauvin-id · Muse Glimmer 1.5");
        let model_only = (None, Some("m".to_string()));
        assert_eq!(pin_label(Some(&model_only)), "(any) · m");
        assert_eq!(pin_label(None), "server default");
        assert_eq!(pin_label(Some(&(None, None))), "server default");
    }

    #[test]
    fn the_labeler_follows_the_chats_model_unless_an_operator_pin_overrides_it() {
        let chat = Some((
            Some("gauvin-id".to_string()),
            Some("Muse Glimmer 1.5".to_string()),
        ));
        // No operator pin: the chat's own provider/model.
        assert_eq!(
            label_model_pin(None, None, chat.clone()),
            Some((Some("gauvin-id".to_string()), Some("Muse Glimmer 1.5".to_string())))
        );
        // An operator pin (either key) overrides the chat's model.
        assert_eq!(
            label_model_pin(Some("openai".to_string()), Some("m-small".to_string()), chat.clone()),
            Some((Some("openai".to_string()), Some("m-small".to_string())))
        );
        assert_eq!(
            label_model_pin(None, Some("m-only".to_string()), chat),
            Some((None, Some("m-only".to_string())))
        );
        // Neither an operator pin nor a known chat model: NO opinion. Reading
        // this as "server default" re-pinned and reminted the hidden session on
        // every pass whose chat had not reported its config yet (gh#111).
        assert_eq!(label_model_pin(None, None, None), None);
        assert_eq!(label_model_pin(None, None, Some((None, None))), None);
    }

    #[test]
    fn the_advisor_slash_command_is_recognised() {
        let prompt = |text: &str| Prompt {
            blocks: vec![PromptBlock::Text { text: text.to_string() }],
        };
        assert!(is_advisor_command(&prompt("/advisor")));
        assert!(is_advisor_command(&prompt("  /Advisor \n")));
        assert!(!is_advisor_command(&prompt("/advisor please")));
        assert!(!is_advisor_command(&prompt("/compact")));
        assert!(!is_advisor_command(&Prompt {
            blocks: vec![
                PromptBlock::Text { text: "/advisor".to_string() },
                PromptBlock::Text { text: "extra".to_string() },
            ],
        }));
    }

    #[test]
    fn lookup_tools_are_not_reviewable_work() {
        assert!(is_lookup_tool("kagi_search_fetch"));
        assert!(is_lookup_tool("kagi_search_fetch · fairphone"));
        assert!(is_lookup_tool("web_search"));
        assert!(is_lookup_tool("web_fetch · https://example.com"));
        assert!(!is_lookup_tool("shell · git diff"));
        assert!(!is_lookup_tool("edit"));
        assert!(!is_lookup_tool("delegate"));
    }
}
