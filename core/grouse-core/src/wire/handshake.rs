// SPDX-License-Identifier: AGPL-3.0-or-later

//! The main-wire `initialize` → new/resume handshake and live session opens.
//!
//! Replay gates, open-failure handling and open-success emission are unchanged;
//! only their home file moved.

use super::*;

impl Conn {
    pub(crate) async fn handshake(
        &self,
        cx: ConnectionTo<Agent>,
        enrich_goose: bool,
    ) -> Result<(), AcpError> {
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        *self.inner.connection.lock() = Some(cx.clone());
        self.set_status(ConnectionStatus::Connecting);

        // initialize: protocolVersion 1 + the desktop's exact client caps
        // (goosed hard-fails parameterized session/new without
        // recipeParameterRequests). `rpc_async` applies the shared 30s control
        // timeout; without it a server that answers pings but not initialize
        // left `connect()` parked for the full 15s ready bound with no reason.
        let init: Value = self
            .rpc_async("initialize", initialize_params_for(enrich_goose))
            .await
            .map_err(|error| {
                AcpError::internal_error().data(format!("initialize failed: {error}"))
            })?;
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        let mut capabilities = crate::session::ServerCapabilities::from_value(&init);
        *self.inner.server_capabilities.lock() = Some(capabilities.clone());
        if capabilities.goose_support.is_none() {
            // Identity alone is not permission to call every unstable method.
            // Verify a read-only method once per endpoint before enabling the
            // Goose enrichment layer; plain endpoints skip this probe entirely.
            let supported = crate::session::probe_goose_support(&cx).await;
            capabilities.goose_support = Some(supported);
            *self.inner.server_capabilities.lock() = Some(capabilities.clone());
        }
        // The second initialize may have reached a different endpoint. Never
        // continue in the old mode: standard discovery needs one enriched
        // retry after a successful probe, while an enriched attempt that sees
        // a plain identity or fails its probe must fall back to standard ACP.
        if let Some(target) =
            crate::session::goose_enrichment_retry_target(&capabilities, enrich_goose)
        {
            // Keep the capability snapshot visible only until run_connection
            // invalidates it; no Goose-gated work may observe this retry as
            // verified. The target is part of the marker so retries are bounded
            // and cannot oscillate between modes.
            return Err(crate::session::goose_enrichment_retry_for(target));
        }
        debug_assert_eq!(self.server_capabilities(), Some(capabilities));

        let spec = self.inner.spec.lock().take();
        // Labelled so an advisory (non-timeout) load failure can skip the
        // rest of the spec handling and still reach `on_ready` + the idle
        // loop: the wire is usable, only the requested chat failed to load.
        'handshake: {
        match spec {
            Some(ConnectSpec::Resume { session_id, cwd }) => {
                let replay_key =
                    crate::session::display_id(self.inner.label.as_deref(), &session_id);
                // Set the open-session id BEFORE the load request: the server
                // may stream replay chunks ahead of the reply (the spine's own
                // gateway test does), and the session-membership gate must not
                // drop them. start_new_session overwrites this if load fails.
                if self.is_closing() {
                    return Err(Self::cancelled_error());
                }
                *self.inner.session_id.lock() = Some(session_id.clone());
                let store = self.store_for(&session_id);
                let suppress_replay = self.inner.suppress_replay.load(Ordering::SeqCst);
                let merge_replay = self.inner.merge_replay.load(Ordering::SeqCst);
                // The replay itself (silent ingest → merge → one repaint) is the
                // shared lifecycle, so this wire cannot drift from the peer's.
                // Race it against shutdown: dropping the future lets the
                // replay guard release its hold, and a cancelled wire must
                // never reach bind_session or emit_config below.
                let endpoint: &dyn crate::session::ChatEndpoint = self;
                let replay = self
                    .race_shutdown(crate::session::replay_session_claim(
                        endpoint,
                        self.inner.host.as_ref(),
                        &store,
                        &replay_key,
                        &cwd,
                        suppress_replay,
                        merge_replay,
                        self.cache_claim(),
                    ))
                    .await;
                let reply = match replay {
                    Ok(Ok(reply)) => reply,
                    Ok(Err(error)) => {
                        // A stale/archived session cannot be resumed. Do NOT
                        // fall back to a fresh session: the client asked for
                        // THIS one, and a silent `session/new` is what made a
                        // tapped thread open as a blank chat (grouse#19). Keep
                        // the painted cache (the best copy of the chat we have —
                        // it stays provisional, so it can never suppress the
                        // replay of a later successful load) and report; the
                        // client decides to retry or to start a new chat.
                        *self.inner.session_id.lock() = None;
                        self.report_open_failed(
                            session_id,
                            format!("session/load failed: {error}"),
                        );
                        // A load that never answered is NOT a Ready handshake:
                        // surface the failure on the status channel and unblock
                        // `connect()` with Err through `on_connection_ended`.
                        // Other load failures stay advisory (the wire is fine).
                        if handshake_timed_out(&error) {
                            return Err(AcpError::internal_error().data(format!(
                                "session/load failed: {error}"
                            )));
                        }
                        break 'handshake;
                    }
                    Err(cancelled) => return Err(cancelled),
                };
                // Use the final verified gate decision, not the pre-probe one.
                let persist_stamp = !self.inner.suppress_replay.load(Ordering::SeqCst)
                    && self.inner.merge_replay.load(Ordering::SeqCst);
                if self.is_closing() {
                    return Err(Self::cancelled_error());
                }
                self.mark_plain_relist();
                self.bind_session(&session_id);
                self.emit_config(&reply);
                if persist_stamp {
                    // The merge fetched the overlap and tail; stamp the
                    // result with the server's current updatedAt.
                    self.inner.host.stamp_probe(&replay_key, true);
                }
            }
            Some(ConnectSpec::New {
                recipe_id,
                project_id,
                mode,
                display,
            }) => {
                self.race_shutdown(self.start_new_session(recipe_id, project_id, mode, display))
                    .await??;
            }
            // Handshake only: the caller is showing something this wire does not
            // own (a peer's chat) or nothing at all, so there is no session to
            // bind — and binding one would repaint the client's transcript.
            // `session/list` and every connection-level call work without a
            // session; the first `open_session` binds.
            Some(ConnectSpec::Attach) => {}
            None => {
                self.race_shutdown(self.start_new_session(None, None, None, true))
                    .await??;
            }
        }
        }

        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        self.on_ready();

        // Keep the connection alive until Core disconnects or the transport
        // ends (either way `connect_with` returns and `on_connection_ended`
        // fires). The shutdown race covers the whole idle span too.
        tokio::select! {
            _ = self.cancelled() => Err(Self::cancelled_error()),
            _ = cx.incoming_closed() => Ok(()),
        }
    }

    /// Extract the text and version to apply from a project_instructions_read
    /// tool reply. Missing instructions clear the stable extra; errors and
    /// malformed replies return None so the caller leaves the previous value
    /// untouched.
    pub(crate) fn project_instruction_update(reply: &Value) -> Option<(String, Option<u64>)> {
        let (_, is_error, payload) = crate::unstable::parse_tool_call_reply(reply);
        if is_error {
            return None;
        }
        let payload = payload?;
        let found = payload
            .get("found")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version = payload.get("version").and_then(Value::as_u64);
        if !found {
            return Some((String::new(), None));
        }
        Some((
            payload
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            version,
        ))
    }

    fn project_tool_fail(&self) {
        *self.inner.project_tool_session.lock() = None;
        *self.inner.project_tool_failed_at.lock() = Some(std::time::Instant::now());
    }

    /// Read project instructions on a hidden auto-mode host. The visible chat
    /// may be in approve mode, where goose rejects client-initiated tool calls.
    async fn project_tool_wire(&self) -> Result<String, String> {
        if !self.supports_goose() {
            *self.inner.project_tool_session.lock() = None;
            return Err("grouse-tools requires a Goose-compatible endpoint".to_string());
        }
        if let Some(wire) = self.inner.project_tool_session.lock().clone() {
            return Ok(wire);
        }
        let failed_at = *self.inner.project_tool_failed_at.lock();
        if failed_at.is_some_and(|at| at.elapsed() < crate::HIDDEN_RETRY_AFTER) {
            return Err("the project host session failed moments ago; retrying shortly".to_string());
        }
        *self.inner.project_tool_failed_at.lock() = None;
        let reply = self
            .rpc_async("session/new", crate::tasks::new_session_params("/"))
            .await
            .map_err(|error| {
                self.project_tool_fail();
                error.to_string()
            })?;
        let wire = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                self.project_tool_fail();
                "session/new returned no session id".to_string()
            })?;
        if let Err(error) = self
            .rpc_async(
                "session/set_mode",
                crate::tasks::set_mode_params(&wire, "auto"),
            )
            .await
        {
            self.project_tool_fail();
            return Err(error.to_string());
        }
        *self.inner.project_tool_session.lock() = Some(wire.clone());
        Ok(wire)
    }

    /// Best-effort project-instruction synchronization for the tag-only path.
    /// Failure to read or apply instructions must never prevent session creation.
    async fn apply_project_prompt(
        &self,
        session_id: &str,
        project_id: &str,
        include_instructions: bool,
    ) {
        if !self.supports_goose() || project_id.trim().is_empty() {
            return;
        }
        let hidden = match self.project_tool_wire().await {
            Ok(wire) => wire,
            Err(error) => {
                eprintln!("grouse-core: project host failed: {error}");
                return;
            }
        };
        let read = crate::grouse_tools::params(
            &hidden,
            crate::grouse_tools::ToolGroup::Projects,
            "project_instructions_read",
            json!({"projectId": project_id}),
        );
        let reply = match self.rpc_async("_goose/unstable/tools/call", read).await {
            Ok(reply) => reply,
            Err(error) => {
                self.project_tool_fail();
                eprintln!("grouse-core: project instructions read failed: {error}");
                return;
            }
        };
        if crate::tasks::is_error(&reply) {
            // Authorization and version conflicts are tool results, not host
            // failures. Keep the hidden session for the next call.
            eprintln!(
                "grouse-core: project instructions read failed: {}",
                crate::tasks::content_text(&reply)
            );
            return;
        }
        let Some((content, version)) = Self::project_instruction_update(&reply) else {
            eprintln!("grouse-core: project instructions read returned no JSON payload");
            return;
        };
        let content = if include_instructions { content } else { String::new() };
        let prompt = crate::session::project_prompt_text(self, project_id, &content).await;
        let set = json!({
            "sessionId": session_id,
            "mode": "append",
            "key": "grouse.project-instructions",
            "text": prompt,
        });
        match self
            .rpc_async("_goose/unstable/session/system-prompt/set", set)
            .await
        {
            Ok(_) => *self.inner.project_instruction_version.lock() = version,
            Err(error) => eprintln!("grouse-core: project instructions apply failed: {error}"),
        }
    }

    async fn apply_project_instructions(&self, session_id: &str, project_id: &str) {
        self.apply_project_prompt(session_id, project_id, true).await;
    }

    fn record_created_session_mode(
        &self,
        session_id: &str,
        requested: Option<&str>,
        tags_supported: bool,
    ) {
        let requested = requested.map(str::trim);
        let effective = if !self.features() || !tags_supported {
            crate::session::UNKNOWN_MODE
        } else if let Some(mode) = requested.filter(|mode| crate::session::MODE_VALUES.contains(mode)) {
            mode
        } else if requested.is_none() {
            crate::session::DEFAULT_MODE
        } else {
            crate::session::UNKNOWN_MODE
        };
        self.inner
            .host
            .session_mode(session_id, effective);
    }

    pub(crate) async fn start_new_session(
        &self,
        recipe_id: Option<String>,
        project_id: Option<String>,
        mode: Option<String>,
        display: bool,
    ) -> Result<(), AcpError> {
        // Presence, not non-emptiness, selects the Goose-only path. An empty
        // project id must not fall through to project instruction injection on
        // a plain endpoint after session/new has already created state.
        let goose_only = recipe_id.as_deref().is_some_and(|id| !id.is_empty())
            || project_id.is_some()
            || mode.as_deref().is_some_and(|mode| !mode.is_empty() && mode != "chat");
        if goose_only && !self.supports_goose() {
            return Err(AcpError::method_not_found()
                .data("recipe, project, and dev-mode sessions require Goose"));
        }
        let project_id = project_id.filter(|id| !id.trim().is_empty());
        let tags_supported = self
            .server_capabilities()
            .is_some_and(|caps| caps.supports_tags());
        if project_id.is_some() && (!self.features() || !tags_supported) {
            return Err(AcpError::method_not_found()
                .data("project sessions require proven Grouse tags"));
        }
        let tag_only = project_id.is_some() && self.features() && tags_supported;
        let params = session_new_params(
            &self.inner.config,
            recipe_id.as_deref(),
            project_id.as_deref(),
            mode.as_deref(),
            tag_only,
            crate::session::SessionNewGates::new(
                self.features(),
                self.supports_goose(),
                tags_supported,
            ),
        );
        let reply: Value = self
            .rpc_async("session/new", params)
            .await
            .map_err(|error| {
                AcpError::internal_error().data(format!("session/new failed: {error}"))
            })?;
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        let session_id = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.record_created_session_mode(&session_id, mode.as_deref(), tags_supported);
        if tag_only {
            if let Some(project) = project_id.as_deref() {
                self.apply_project_prompt(&session_id, project, self.projects()).await;
            }
        }
        // A cold `connect()` may create a throwaway session while the UI still
        // shows the last chat's cached paint; keep that paint. With nothing
        // painted (a first launch), or for an explicit new chat, show it.
        if display || self.inner.hub.displayed_key().is_none() {
            self.bind_new_session(&session_id);
        } else {
            *self.inner.session_id.lock() = Some(session_id);
        }
        self.emit_config(&reply);
        Ok(())
    }

    /// Live-wire `session/new` without tearing the connection down. Used by
    /// `Core::new_session` when a Ready connection with the same host/port/key
    /// already exists — avoids the `old.shutdown()` race that killed in-flight
    /// `sources/create` during project creation. Returns the new session id.
    pub(crate) async fn live_new_session_async(
        &self,
        recipe_id: Option<String>,
        project_id: Option<String>,
        mode: Option<String>,
    ) -> Result<String, AcpError> {
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        let generation = self.generation();
        let goose_only = recipe_id.as_deref().is_some_and(|id| !id.is_empty())
            || project_id.is_some()
            || mode.as_deref().is_some_and(|mode| !mode.is_empty() && mode != "chat");
        if goose_only && !self.supports_goose() {
            return Err(AcpError::method_not_found()
                .data("recipe, project, and dev-mode sessions require Goose"));
        }
        let project_id = project_id.filter(|id| !id.trim().is_empty());
        let tags_supported = self
            .server_capabilities()
            .is_some_and(|caps| caps.supports_tags());
        if project_id.is_some() && (!self.features() || !tags_supported) {
            return Err(AcpError::method_not_found()
                .data("project sessions require proven Grouse tags"));
        }
        let tag_only = project_id.is_some() && self.features() && tags_supported;
        let params = session_new_params(
            &self.inner.config,
            recipe_id.as_deref(),
            project_id.as_deref(),
            mode.as_deref(),
            tag_only,
            crate::session::SessionNewGates::new(
                self.features(),
                self.supports_goose(),
                tags_supported,
            ),
        );
        let reply: Value = self.rpc_async("session/new", params).await?;
        let session_id = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.record_created_session_mode(&session_id, mode.as_deref(), tags_supported);
        if tag_only {
            if let Some(project) = project_id.as_deref() {
                self.apply_project_prompt(&session_id, project, self.projects()).await;
            }
        }
        if self.is_closing() || self.generation() != generation {
            return Err(Self::cancelled_error());
        }
        self.bind_new_session(&session_id);
        self.emit_config(&reply);
        Ok(session_id)
    }

    /// `session/new` that does NOT adopt the reply.
    ///
    /// `live_new_session_async` binds the new session to the connection, which is
    /// right for a chat the user asked for and wrong for anything created in the
    /// background: a thread's conversation is minted while the reader may be
    /// mid-sentence in another chat, and binding it would silently move them.
    pub(crate) async fn new_session_detached(
        &self,
        project_id: Option<&str>,
        tags: &[(String, String)],
    ) -> Result<String, AcpError> {
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        if !self.supports_goose() {
            return Err(AcpError::method_not_found()
                .data("thread sessions require a Goose-compatible endpoint"));
        }
        let tags_supported = self
            .server_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tags());
        if project_id.is_some() && (!self.features() || !tags_supported) {
            return Err(AcpError::method_not_found()
                .data("project sessions require proven Grouse tags"));
        }
        let mut params = session_new_params(
            &self.inner.config,
            None,
            project_id,
            None,
            project_id.is_some(),
            crate::session::SessionNewGates::new(
                self.features(),
                self.supports_goose(),
                tags_supported,
            ),
        );
        // Organising tags (`grouse.role`, `grouse.item`, `grouse.area`): goose stores
        // them at creation only, so a chat that should be findable by them has to carry
        // them from its first call.
        if self.features()
            && self.supports_goose()
            && self
                .server_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tags())
            && !tags.is_empty()
        {
            crate::session::add_tags(&mut params, tags);
        }
        let reply: Value = self.rpc_async("session/new", params).await?;
        let session_id = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some(project) = project_id {
            // Detached sessions are the assistant's own chats. Apply the
            // Grouse-owned persona directly; empty new sessions are not yet
            // listable, so this path intentionally does not use a list proof.
            self.apply_project_instructions(&session_id, project).await;
        }
        Ok(session_id)
    }

    /// Live-wire `session/load` — same wire-reuse rationale as
    /// `live_new_session_async`. Verification and replay-gate publication are
    /// owned by `session::replay_session`, so there is no second verifier here
    /// that could outlive this connection and roll back a newer open.
    pub(crate) async fn live_load_session_async(
        &self,
        session_id: String,
        cwd: String,
        suppress_replay: bool,
        merge_replay: bool,
        cache_claim: crate::session::CacheInvalidationClaim,
    ) -> Result<(), AcpError> {
        // NOTE: the gate/session id is ALREADY this session (`prebind_session`,
        // called by the open before the cwd round trip), so a failure cannot be
        // "restored" to the previous chat from here — see the Err arm below for
        // what a failed load leaves behind.
        let generation = self.generation();
        let store = self.store_for(&session_id);
        let replay_key = crate::session::display_id(self.inner.label.as_deref(), &session_id);
        self.inner.session_id.lock().replace(session_id.clone());
        let endpoint: &dyn crate::session::ChatEndpoint = self;
        let reply = crate::session::replay_session_claim(
            endpoint,
            self.inner.host.as_ref(),
            &store,
            &replay_key,
            &cwd,
            suppress_replay,
            merge_replay,
            cache_claim,
        )
        .await;
        if self.is_closing() || self.generation() != generation {
            endpoint.reset_replay_gates();
            return Err(Self::cancelled_error());
        }
        // Preserve the final decision before reset_replay_gates clears it.
        let persist_stamp = self.inner.merge_replay.load(Ordering::SeqCst)
            && !self.inner.suppress_replay.load(Ordering::SeqCst);
        // Disarm the replay gates for the NEXT load: a fresh-cache open arms
        // `suppress_replay`, and a later full rebuild (resync) that did not reset
        // it would have every replayed row dropped — an empty transcript.
        endpoint.reset_replay_gates();
        let reply = reply.inspect_err(|_| {
            // The load never happened, so the connection must NOT keep claiming
            // this session (grouse#19): nothing is bound, and the gate names
            // nothing, until a retry or a new chat binds one.
            *self.inner.session_id.lock() = None;
        })?;
        self.mark_plain_relist();
        self.bind_session(&session_id);
        self.emit_config(&reply);
        if persist_stamp {
            self.inner.host.stamp_probe(&replay_key, true);
        }
        Ok(())
    }

}
/// The `session/new` params. `_meta.client` present ⇒ `SessionType::User`, so
/// Desktop/CLI can see these chats. `recipeId` starts a recipe session. Grouse
/// project association is written only as a proven `grouse.project` tag; the
/// legacy Goose `projectId` field is never emitted.
pub(crate) fn session_new_params_with_project_mode(
    config: &ServerConfig,
    recipe_id: Option<&str>,
    project_id: Option<&str>,
    mode: Option<&str>,
    tag_only: bool,
    gates: crate::session::SessionNewGates,
) -> Value {
    if tag_only && gates.features && gates.goose_support && gates.tags_supported {
        return crate::session::session_new_params_tag_only(
            &config.client_id,
            &config.cwd,
            recipe_id,
            project_id,
            mode,
            gates,
        );
    }
    crate::session::session_new_params(
        &config.client_id,
        &config.cwd,
        recipe_id,
        project_id,
        mode,
        gates,
    )
}

pub(crate) fn session_new_params(
    config: &ServerConfig,
    recipe_id: Option<&str>,
    project_id: Option<&str>,
    mode: Option<&str>,
    projects_enabled: bool,
    gates: crate::session::SessionNewGates,
) -> Value {
    session_new_params_with_project_mode(
        config,
        recipe_id,
        project_id,
        mode,
        projects_enabled,
        gates,
    )
}

/// Did a handshake RPC fail because the host never answered (as opposed to
/// answering with an error)? Only a timeout gets a terminal status and a
/// `ready` error; a rejected `session/load` stays advisory (grouse#19).
pub(crate) fn handshake_timed_out(error: &AcpError) -> bool {
    let text = error.to_string().to_lowercase();
    text.contains("timed out") || text.contains("gave no answer")
}

/// The `initialize` params: protocolVersion 1 + the client capabilities the
/// goosed server needs (fs, elicitation form, and the goose `_meta` gate for
/// custom notifications + parameterized recipes + MCP-App hosting.
///
/// `mcpHostCapabilities.extensions["io.modelcontextprotocol/ui"]` is what makes
/// the server's `host_supports_mcp_apps()` gate true over ACP; without it goose
/// never hydrates a tool's `_meta.ui.resourceUri` into the trusted
/// `_meta.goose.mcpApp` on the tool_call update, and every MCP App (the
/// autovisualiser charts included) silently degrades to a plain tool chip.
pub(crate) fn initialize_params_for(enrich_goose: bool) -> Value {
    crate::session::initialize_params_for(enrich_goose)
}

/// The `session/list` params: list user + ACP sessions (desktop listSessions).
pub(crate) fn session_list_params(cursor: Option<&str>, tags: &[(String, String)]) -> Value {
    crate::session::session_list_params(cursor, tags)
}

pub(crate) fn session_list_params_for_endpoint(
    cursor: Option<&str>,
    tags: &[(String, String)],
    goose: bool,
) -> Value {
    if goose {
        session_list_params(cursor, tags)
    } else {
        crate::session::session_list_params_for_endpoint(cursor, tags, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_instruction_text_handles_found_missing_and_errors() {
        let found = json!({
            "content": [{"type": "text", "text": "{\"found\":true,\"content\":\"Be precise\",\"version\":3}"}]
        });
        assert_eq!(
            Conn::project_instruction_update(&found),
            Some(("Be precise".to_string(), Some(3)))
        );

        let missing = json!({
            "content": [{"type": "text", "text": "{\"found\":false}"}]
        });
        assert_eq!(Conn::project_instruction_update(&missing), Some((String::new(), None)));

        let error = json!({
            "isError": true,
            "content": [{"type": "text", "text": "unknown tool"}]
        });
        assert_eq!(Conn::project_instruction_update(&error), None);

        let malformed = json!({
            "content": [{"type": "text", "text": "not json"}]
        });
        assert_eq!(Conn::project_instruction_update(&malformed), None);
    }
}

