// SPDX-License-Identifier: AGPL-3.0-or-later

//! My Day board: task lists, thread map, thread conversations and their notes.
//! The facade, records and shared state stay in `lib.rs`; this module
//! contributes inherent `impl Core` methods only. Behaviour is unchanged.

use super::*;

impl Core {
    /// One deterministic tool call. Any failure drops the cached hidden session:
    /// a refusal is what an evicted or restarted session looks like, and
    /// recreating it is cheaper than diagnosing which.
    /// One grouse tool call, with the merged-extension compatibility retry (see
    /// [`Core::call_grouse_tool`]).
    pub(crate) async fn tasks_call<F: Fn(&str) -> Value>(&self, build: F) -> Result<String, String> {
        if !self.grouse_tools_wanted() {
            return Err("grouse-tools is disabled in Grouse settings".to_string());
        }
        if !self
            .inner
            .conn
            .lock()
            .as_ref()
            .is_some_and(|conn| conn.is_ready() && conn.supports_goose())
        {
            return Err("grouse-tools requires a Goose-compatible endpoint".to_string());
        }
        let (conn, wire) = self.tasks_wire().await?;
        let reply = self.call_grouse_tool(conn.as_ref(), build(&wire)).await;
        match reply {
            Ok(reply) => {
                let text = crate::tasks::content_text(&reply);
                if crate::tasks::is_error(&reply) {
                    *self.inner.tasks_session.lock() = None;
                    self.hidden_failed("tasks");
                    Err(text)
                } else {
                    Ok(text)
                }
            }
            Err(e) => {
                *self.inner.tasks_session.lock() = None;
                self.hidden_failed("tasks");
                Err(e.to_string())
            }
        }
    }

    /// One contract call: canonical `grouse-tools` first, legacy pair only on an
    /// explicit unknown-tool answer. Both `name` and `extensionName` move together,
    /// the selected pair is remembered per ENDPOINT + tool group, and only a
    /// non-error result is cached. Versioned capabilities have no legacy alternate.
    pub(crate) async fn call_grouse_tool(
        &self,
        conn: &dyn crate::session::ChatEndpoint,
        params: Value,
    ) -> Result<Value, crate::spine::AcpError> {
        if !self.grouse_tools_wanted() {
            return Err(crate::spine::AcpError::invalid_params()
                .data("grouse-tools is disabled in Grouse settings"));
        }
        if !conn.is_ready() || !conn.supports_goose() {
            return Err(crate::spine::AcpError::method_not_found()
                .data("_goose/unstable/tools/call requires a Goose-compatible endpoint"));
        }
        let Some((canonical, group)) = crate::grouse_tools::canonical_params(&params) else {
            return Err(crate::spine::AcpError::invalid_params()
                .data("not a tool in the grouse-tools contract"));
        };
        let legacy = crate::grouse_tools::legacy_params(&canonical, group);
        let legacy_key = crate::grouse_tools::legacy_key(group);
        let endpoint = conn.label().unwrap_or_default();
        let cache_key = format!("{endpoint}:{}", group.cache_key());
        let remembered = self.inner.tool_prefix.lock().get(&cache_key).cloned();
        let prefer_legacy = legacy.is_some() && remembered.as_deref() == legacy_key;
        let first = if prefer_legacy {
            legacy.clone().expect("checked above")
        } else {
            canonical.clone()
        };
        let second = if prefer_legacy { Some(canonical.clone()) } else { legacy.clone() };
        let first_key = if prefer_legacy {
            legacy_key.unwrap_or(crate::grouse_tools::EXTENSION_KEY)
        } else {
            crate::grouse_tools::EXTENSION_KEY
        };
        let second_key = if prefer_legacy {
            crate::grouse_tools::EXTENSION_KEY
        } else {
            legacy_key.unwrap_or(crate::grouse_tools::EXTENSION_KEY)
        };
        let succeeded = |reply: &Result<Value, crate::spine::AcpError>| {
            matches!(reply, Ok(value) if !crate::tasks::is_error(value))
        };

        let reply = crate::session::request(conn, "_goose/unstable/tools/call", first).await;
        if succeeded(&reply) {
            self.inner.tool_prefix.lock().insert(cache_key.clone(), first_key.to_string());
        }
        if !crate::grouse_tools::is_unknown_tool(&reply) {
            return reply;
        }
        let Some(second) = second else {
            return reply;
        };
        let retried = crate::session::request(conn, "_goose/unstable/tools/call", second).await;
        if succeeded(&retried) {
            self.inner.tool_prefix.lock().insert(cache_key, second_key.to_string());
        }
        retried
    }

    /// All three lists in one `on_tasks`. Sent together because the tab paints them
    /// together; separate callbacks would let it show a half-updated set.
    ///
    /// The same document carries the thread map, and a refresh is also the moment to
    /// mint the conversations a new thread has not got yet — see `threads_sync`.
    pub(crate) async fn tasks_refresh_now(&self) {
        if !self.main_goose_supported() {
            return;
        }
        // One refresh at a time: this path creates thread conversations, and a
        // concurrent second pass would create them again (see the field's comment).
        let _one_at_a_time = self.inner.tasks_refresh_lock.lock().await;
        let open = self
            .tasks_call(|wire| crate::tasks::open_params(wire, 60))
            .await;
        let done = self
            .tasks_call(|wire| crate::tasks::done_params(wire, 20))
            .await;
        let tasks = self
            .tasks_call(|wire| crate::tasks::task_params(wire, 20))
            .await;
        let labels = crate::tasks::labels(
            open.as_deref().ok(),
            tasks.as_deref().ok(),
        );
        let notes = crate::tasks::thread_notes(
            open.as_deref().ok(),
            tasks.as_deref().ok(),
        );
        if !notes.is_empty() {
            *self.inner.last_notes.lock() = notes.clone();
        }
        if open.is_ok() {
            *self.inner.issue_rows.lock() = crate::tasks::issue_rows(open.as_deref().ok());
        }
        let (map, mut error) = self.threads_read().await;
        // Paint first: the lists are the tab, and a first run has several conversations
        // to create. The re-emit below carries them.
        let envelope = self.emit_tasks(&open, &done, &tasks, &map, error.clone());
        self.save_my_day(&envelope);
        if self.threads_sync(&labels, &notes).await {
            let (map, err) = self.threads_read().await;
            error = err.or(error);
            let envelope = self.emit_tasks(&open, &done, &tasks, &map, error);
            self.save_my_day(&envelope);
        }
    }

    /// Remember a complete board so the next cold open paints instead of spinning.
    ///
    /// Gated on completeness rather than on "an envelope arrived": a refresh whose
    /// `open` call failed still produces a document (with `errors.open`), and
    /// caching that would replay an empty board as if the server had said so.
    pub(crate) fn save_my_day(&self, envelope: &str) {
        self.inner
            .cache
            .save_tasks(envelope, crate::tasks::envelope_is_complete(envelope));
    }

    pub(crate) fn emit_tasks(
        &self,
        open: &Result<String, String>,
        done: &Result<String, String>,
        tasks: &Result<String, String>,
        threads: &std::collections::BTreeMap<String, String>,
        thread_error: Option<String>,
    ) -> String {
        let envelope = crate::tasks::envelope_threads(
            open.clone(),
            done.clone(),
            tasks.clone(),
            threads,
            thread_error,
        );
        self.inner.listener.on_tasks(envelope.clone());
        envelope
    }

    /// Read the label -> conversation map, replacing the cache when the server answers.
    ///
    /// A failed read keeps the previous map: the map is why a tap opens the right chat,
    /// and a transient refusal must not make every thread look like it has none (which
    /// is what mints duplicates).
    pub(crate) async fn threads_read(
        &self,
    ) -> (std::collections::BTreeMap<String, String>, Option<String>) {
        match self
            .tasks_call(crate::tasks::thread_map_params)
            .await
        {
            Ok(text) => {
                let map = crate::tasks::parse_threads(&text);
                *self.inner.thread_map.lock() = map.clone();
                (map, None)
            }
            Err(e) => {
                let cached = self.inner.thread_map.lock().clone();
                (cached, Some(e))
            }
        }
    }

    /// Mint the conversation for every label that has none. Returns whether anything
    /// was created, so the caller re-emits only when the answer moved.
    ///
    /// BOUNDED per refresh (`MAX_NEW_THREADS`): a board with twenty new labels must not
    /// turn one refresh into sixty round trips, and each creation is three (session/new,
    /// rename, link). The rest converge on the following refreshes.
    pub(crate) async fn threads_sync(
        &self,
        labels: &[String],
        notes: &std::collections::BTreeMap<String, Vec<crate::tasks::ContextNote>>,
    ) -> bool {
        const MAX_NEW_THREADS: usize = 4;
        let mut created = false;
        let mut tried = 0usize;
        for label in labels {
            if tried >= MAX_NEW_THREADS {
                break;
            }
            if self.inner.thread_map.lock().contains_key(label) {
                continue;
            }
            // Someone else may have created it between our read and now (a second
            // client, or an earlier refresh): ask again before minting, because a
            // duplicate conversation is worse than a slightly stale one.
            let (fresh, _) = self.threads_read().await;
            if fresh.contains_key(label) {
                continue;
            }
            tried += 1;
            // Silent by design: this is background work with a live fallback (the tap
            // still opens a chat), and the tab shows `errors.threads` when the MAP itself
            // could not be read. A failure here is retried on the next refresh.
            if self
                .create_thread(
                    label,
                    notes.get(label).map(Vec::as_slice),
                    &crate::tasks::thread_title(label),
                    &area_tags(label),
                )
                .await
                .is_ok()
            {
                created = true;
            }
        }
        created
    }

    /// Create one thread conversation: `session/new` filed under the assistant project,
    /// renamed "Thread: <Label>", and recorded in the server-side map.
    ///
    /// The name matters: it is what every thread chat has always been called, so the
    /// sessions created before this map existed keep their identity.
    pub(crate) async fn create_thread(
        &self,
        label: &str,
        notes: Option<&[crate::tasks::ContextNote]>,
        title: &str,
        tags: &[(String, String)],
    ) -> Result<String, String> {
        // Asked again here, not just by the caller: this runs from a tap as well as
        // from a refresh, and both can be in flight at once.
        if let Some(existing) = self.inner.thread_map.lock().get(label).cloned() {
            return Ok(existing);
        }
        let conn = self.inner.conn.lock().clone().ok_or("not connected")?;
        if !conn.is_ready() {
            return Err("not connected".into());
        }
        if !conn.supports_goose() {
            return Err("thread creation requires a Goose-compatible endpoint".into());
        }
        let project = self.assistant_project();
        let id = conn
            .new_session_detached(Some(&project), tags)
            .await
            .map_err(|e| e.to_string())?;
        if id.is_empty() {
            return Err("session/new returned no id".into());
        }
        let title = title.to_string();
        let _ = conn
            .rpc_async(
                "_goose/unstable/session/rename",
                json!({ "sessionId": id, "title": title }),
            )
            .await;
        let wire = id.clone();
        let name = title.clone();
        let label_owned = label.to_string();
        let link = self
            .tasks_call(move |hidden| {
                crate::tasks::link_params(hidden, &label_owned, &wire, &name)
            })
            .await;
        // The session exists and is named; without the link the next refresh would mint
        // another one, so the failure has to come out rather than leave a duplicate seed
        // behind.
        link?;
        self.inner
            .thread_map
            .lock()
            .insert(label.to_string(), id.clone());
        // The context: a thread chat that starts blank makes the reader (and the model)
        // work out which area it is. Best effort — a relay failure must not fail the
        // creation, the conversation already exists and is linked.
        if let Some(notes) = notes {
            self.write_thread_notes(label, notes).await;
        }
        Ok(id)
    }

    /// Put the area's rows into the session's SYSTEM PROMPT, where they cannot be lost.
    ///
    /// The notes (below) are a record written into history: once, best-effort, deduped by a
    /// text search, and summarised away when a thread gets long. This is the channel that
    /// makes a thread HAVE its area — goose re-sends `system_prompt_extras` on every
    /// inference, keyed, so a re-set replaces rather than accumulates. One round trip on
    /// open, and the prompt cache is invalidated when the text changes, so it is done on
    /// OPEN and not per turn.
    ///
    /// Silent on failure, like the notes: a thread still opens and still has its record.
    pub(crate) async fn set_thread_context(&self, label: &str, session_id: &str) {
        let Some(notes) = self.inner.last_notes.lock().get(label).cloned() else {
            return;
        };
        let text = crate::tasks::thread_context_text(&notes);
        if text.is_empty() {
            return;
        }
        let Some(conn) = self.inner.conn.lock().clone() else {
            return;
        };
        if !conn.supports_goose() {
            return;
        }
        let params = crate::tasks::thread_prompt_params(session_id, &text);
        if let Err(e) = conn
            .rpc_async("_goose/unstable/session/system-prompt/set", params)
            .await
        {
            eprintln!("[thread-context] {label}: {e}");
        }
    }

    /// Offer a thread's context notes to its conversation.
    ///
    /// Best effort and idempotent by the relay's own rule (it writes a note only when the
    /// conversation does not already mention that note's key), so this is a no-op on a
    /// thread that is already current and a repair on one that is not. Each note is one
    /// deterministic `thread_note` round trip — no model turn — so a thread that gains an
    /// item costs exactly one call the next time it is opened.
    pub(crate) async fn write_thread_notes(&self, label: &str, notes: &[crate::tasks::ContextNote]) {
        for note in notes {
            let label_owned = label.to_string();
            let text = note.text.clone();
            let key = note.key.clone();
            if let Err(e) = self
                .tasks_call(move |wire| {
                    crate::tasks::note_params(wire, &label_owned, &text, &key)
                })
                .await
            {
                // Silent until 2026-11-04, and that silence is why a batch of threads opened
                // blank with nobody able to say why: the notes are best effort, so the
                // failure has to be visible SOMEWHERE.
                eprintln!("[thread-note] {label} {}: {e}", note.key);
            }
        }
    }

    /// Offer a thread's context to a conversation that may already exist.
    ///
    /// Best effort and idempotent by the relay's own rule (the `key`), so it is a no-op on
    /// a thread that is current and a repair on one that is not — including one minted
    /// before the notes carried detail, which is why it runs on every open and not just at
    /// mint. Runs off the caller's thread: `open_thread` is a tap handler and must not
    /// wait on tool calls.
    pub(crate) fn seed_thread_once(&self, label: &str) {
        let Some(notes) = self.inner.last_notes.lock().get(label).cloned() else {
            return;
        };
        let this = self.clone();
        let label = label.to_string();
        crate::roam::runtime().spawn(async move {
            this.write_thread_notes(&label, &notes).await;
        });
    }

    /// The open half shared by area and issue chats: open the mapped conversation, or
    /// create it (titled and tagged) the first time.
    pub(crate) fn open_conversation(&self, label: String, title: String, tags: Vec<(String, String)>) {
        if let Some(id) = self.inner.thread_map.lock().get(&label).cloned() {
            // The chat exists — but it may still be EMPTY, and an empty thread chat is the
            // "pre-opened with the context" promise broken: it happens whenever the relay
            // could not write at mint time, and for every thread that predates the notes.
            // The relay writes only keys the conversation does not already mention, so this
            // is safe to repeat — and it is how a thread gains an item it did not have last
            // time it was opened.
            self.seed_thread_once(&label);
            // The structural half: the rows go into the SESSION's prompt, so the thread has
            // its area even when the record above was never written, or has been
            // compacted away.
            let (this_label, this_id) = (label.clone(), id.clone());
            let this = self.clone();
            crate::roam::runtime().spawn(async move {
                this.set_thread_context(&this_label, &this_id).await;
            });
            self.inner.listener.on_thread_ready(label, id);
            return;
        }
        let this = self.clone();
        crate::roam::runtime().spawn(async move {
            let notes = this.inner.last_notes.lock().get(&label).cloned();
            match this.create_thread(&label, notes.as_deref(), &title, &tags).await {
                Ok(id) => {
                    this.set_thread_context(&label, &id).await;
                    this.inner
                        .listener
                        .on_thread_ready(label.clone(), id);
                    this.seed_thread_once(&label);
                }
                Err(e) => this.alert(format!("could not open the {label} thread ({e})")),
            }
        });
    }

    /// A mutation, then a refresh: the UI reflects server state, never a local
    /// patch of it (the rule the unstable shim's list replies already follow).
    pub(crate) async fn task_action<F: Fn(&str) -> Value>(&self, build: F) {
        match self.tasks_call(build).await {
            Ok(_) => self.tasks_refresh_now().await,
            Err(e) => self.alert(format!("My Day: the change was not saved ({e})")),
        }
    }
}

/// The tags an AREA chat is created with (docs/CARDS.md, "Organising chats").
pub(crate) fn area_tags(label: &str) -> Vec<(String, String)> {
    vec![
        ("grouse.role".to_string(), "area".to_string()),
        ("grouse.area".to_string(), label.to_string()),
    ]
}

/// The tags an ISSUE chat is created with: what it is, which item, and the item's area
/// when it has one, so per-area grouping can be added later without a migration.
pub(crate) fn issue_tags(row: &crate::tasks::IssueRow) -> Vec<(String, String)> {
    let mut tags = vec![
        ("grouse.role".to_string(), "issue".to_string()),
        ("grouse.item".to_string(), row.id.clone()),
    ];
    if !row.thread.is_empty() {
        tags.push(("grouse.area".to_string(), row.thread.clone()));
    }
    tags
}

fn prepared_send_capability(reply: &Value) -> Result<(), String> {
    if crate::tasks::is_error(reply) {
        return Err(crate::tasks::content_text(reply));
    }
    let info: Value = serde_json::from_str(&crate::tasks::content_text(reply))
        .map_err(|_| "grouse-tools returned an invalid identity response".to_string())?;
    let version = info.get("contractVersion").and_then(Value::as_u64).unwrap_or(0);
    let capable = info
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|caps| caps.iter().any(|cap| cap.as_str() == Some("prepared_send")))
        .unwrap_or(false);
    if version < crate::grouse_tools::CONTRACT_VERSION || !capable {
        return Err(format!(
            "grouse-tools {} does not support prepared send (contract {} required); update grouse-tools — no mail was sent",
            info.get("version").and_then(Value::as_str).unwrap_or("unknown"),
            crate::grouse_tools::CONTRACT_VERSION,
        ));
    }
    Ok(())
}

fn send_outcome_is_unknown(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("unknownsendoutcome")
        || message.contains("outcome is unknown")
        || message.contains("check sent")
}

impl Core {
    /// Prepared send is a versioned grouse-tools operation. The client supplies only
    /// the exact hash and confirmed envelope; the server validates and executes the one
    /// allowlisted action and records the result. No direct Nextcloud call remains here.
    pub(crate) async fn run_prepared_send(&self, id: &str, content: &str, to: &str, cc: &str) {
        let (conn, wire) = match self.tasks_wire().await {
            Ok(found) => found,
            Err(e) => {
                self.alert(format!("Not sent: {e}"));
                return;
            }
        };
        let info = self
            .call_grouse_tool(conn.as_ref(), crate::tasks::info_params(&wire))
            .await;
        match info {
            Ok(reply) => {
                if let Err(e) = prepared_send_capability(&reply) {
                    self.alert(format!("Not sent: {e}"));
                    return;
                }
            }
            Err(e) => {
                self.alert(format!(
                    "Not sent: could not verify the grouse-tools contract ({e}); no mail was sent"
                ));
                return;
            }
        }

        let outcome = self
            .call_grouse_tool(
                conn.as_ref(),
                crate::tasks::prepared_send_params(&wire, id, content, to, cc),
            )
            .await;
        match outcome {
            Ok(value) if crate::tasks::is_error(&value) => {
                let message = crate::tasks::content_text(&value);
                if send_outcome_is_unknown(&message) {
                    self.alert(format!(
                        "The reply may or may not have been sent ({message}). Check Sent before trying again."
                    ));
                } else {
                    self.alert(format!("Not sent: {message}"));
                }
            }
            Ok(_) => {
                // grouse-tools recorded `sent`; the refresh that follows paints the row.
            }
            Err(e) => {
                // The request may have reached grouse-tools and then the mail server.
                // Never turn a lost response into an invitation to send a duplicate.
                self.alert(format!(
                    "The reply may or may not have been sent ({e}). Check Sent before trying again."
                ));
            }
        }
    }
}

#[cfg(test)]
mod prepared_send_tests {
    use super::*;

    #[test]
    fn identity_must_advertise_the_prepared_send_capability() {
        let good = json!({"content": [{"type": "text", "text": format!(
            r#"{{"version":"{}","contractVersion":1,"capabilities":["prepared_send"]}}"#,
            crate::version::GROUSE_VERSION,
        )}],
            "isError": false});
        assert!(prepared_send_capability(&good).is_ok());
        let old = json!({"content": [{"type": "text", "text":
            r#"{"version":"0.3.0","contractVersion":0,"capabilities":[]}"#}],
            "isError": false});
        assert!(prepared_send_capability(&old).unwrap_err().contains("no mail was sent"));
    }

    #[test]
    fn only_an_explicit_unknown_outcome_gets_the_check_sent_wording() {
        assert!(send_outcome_is_unknown("UnknownSendOutcome: outcome is unknown; check Sent"));
        assert!(send_outcome_is_unknown("the outcome is unknown"));
        assert!(!send_outcome_is_unknown("mail refused"));
    }

    #[test]
    fn prepared_send_params_carry_only_the_confirmation() {
        let params = crate::tasks::prepared_send_params("w", "i", "h", "a@example.org", "");
        assert_eq!(params["name"], "grouse-tools__state_prepared_send");
        assert_eq!(params["extensionName"], "grouse-tools");
        assert_eq!(params["arguments"], json!({
            "id": "i", "content": "h", "to": "a@example.org", "cc": ""
        }));
        assert!(params["arguments"].get("body").is_none());
        assert!(params["arguments"].get("action").is_none());
    }
}
