// SPDX-License-Identifier: AGPL-3.0-or-later

//! GrouseUnstable: the goose-fork `_goose/unstable/...` shim (CONTRACT §5), marked for
//! retirement as GDK absorbs each feature.
//!
//! Every method is `conn.rpc(method, params)` plus a reply handler, mirroring the desktop's
//! `AcpClient::response()` dispatch table exactly (src/acpclient.cpp): list replies emit the
//! payload on the listener; mutation replies carry no useful body, so the handler re-requests
//! the list and emits that — the UI reflects server state, never a local patch.
//!
//! Wire params are the union of the desktop + Android shapes (contract inventory §1.1): the
//! Android-only methods `recipes/save`, `schedules/delete`, `session/working-dir/update` and
//! `tools/call` are part of the CONTRACT surface and are implemented here with Android's params.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parking_lot::Mutex;

use serde_json::{json, Value};

use crate::spine::{self, PendingRequest, RpcConn};
use crate::{GrouseUnstableListener, SessionOwner};

/// The unstable `_goose/unstable/...` shim (CONTRACT §5), retiring with `grouse-unstable`.
///
/// Constructed independently of [`crate::Core`]; the live connection is resolved per call
/// through `spine::current_conn()`, so these intents no-op (or error) while disconnected —
/// exactly like the desktop's guarded `rpc` calls.
#[derive(uniffi::Object)]
pub struct GrouseUnstable {
    listener: Arc<dyn GrouseUnstableListener>,
    /// Deregisters the server-request listener when this object goes away.
    _requests: spine::ServerRequestListenerGuard,
    /// Deregisters the custom-notification listener when this object goes away.
    _notifications: spine::NotificationListenerGuard,
    /// Hidden auto-mode sessions used for deterministic project tool calls, keyed by
    /// endpoint label (empty for the main wire).
    project_sessions: Mutex<HashMap<String, String>>,
    /// Failed project host sessions cool down before another Goose agent is minted.
    project_backoff: Mutex<HashMap<String, std::time::Instant>>,
    /// Client-side project feature gate, mirrored from Core by each client.
    projects_enabled: AtomicBool,
    /// Owning Core for independently constructed shims. When present, routing
    /// stays on this Core even if another Core becomes the process-global current
    /// connection; standalone/test shims retain the legacy fallback.
    owner: Arc<Mutex<Option<std::sync::Weak<crate::Core>>>>,
    /// Test-only direct connection, avoiding process-global current-connection
    /// races when many Core/shim tests run concurrently.
    #[allow(dead_code)]
    test_connection: Mutex<Option<Arc<dyn RpcConn>>>,
}

#[uniffi::export]
impl GrouseUnstable {
    #[uniffi::constructor]
    pub fn new(listener: Box<dyn GrouseUnstableListener>) -> Arc<Self> {
        let listener: Arc<dyn GrouseUnstableListener> = Arc::from(listener);
        let owner: Arc<Mutex<Option<std::sync::Weak<crate::Core>>>> = Arc::new(Mutex::new(None));
        let notification_owner = owner.clone();
        // Server → client requests (recipe-params / elicitation) arrive at the spine; it
        // parks the responder and fans out the raw request here so the UI can opt into
        // answering via respond_recipe_params / respond_elicitation (CONTRACT §5).
        let _requests = spine::register_server_request_listener({
            let listener = Arc::clone(&listener);
            Arc::new(move |method: &str, owner: SessionOwner, request_id: String, params: Value| {
                Self::dispatch_server_request(&*listener, method, owner, request_id, params);
            })
        });
        // Goose-custom notifications (gated on `customNotifications`): `status_message` →
        // compaction status, `message_usage` → per-message tok/s + cost (CONTRACT §5).
        let _notifications = spine::register_notification_listener({
            let listener = Arc::clone(&listener);
            Arc::new(move |method: &str, params: Value| {
                let active = notification_owner
                    .lock()
                    .as_ref()
                    .and_then(|owner| owner.upgrade())
                    .and_then(|core| core.active_session_id());
                Self::dispatch_notification_with_active(&*listener, method, params, active);
            })
        });
        Arc::new(Self {
            listener,
            _requests,
            _notifications,
            project_sessions: Mutex::new(HashMap::new()),
            project_backoff: Mutex::new(HashMap::new()),
            projects_enabled: AtomicBool::new(false),
            owner,
            test_connection: Mutex::new(None),
        })
    }

    /// Bind this shim to its owning Core. Clients construct Core and the shim
    /// independently; without this, a second Core could redirect routing and
    /// cwd invalidation through the process-global current connection.
    pub fn set_owner(&self, core: Arc<crate::Core>) {
        let owner_id = Arc::as_ptr(&core) as usize;
        self._requests.set_owner(owner_id);
        self._notifications.set_owner(owner_id);
        *self.owner.lock() = Some(Arc::downgrade(&core));
    }

    // -----------------------------------------------------------------------
    // Session intents
    // -----------------------------------------------------------------------

    /// Inject text into the RUNNING turn. The server validates `expected_run_id` so a run
    /// that ended between typing and sending fails loudly instead of starting a stray turn.
    /// The reply streams back as chunks (nothing to do here).
    pub fn steer(&self, text: String, expected_run_id: String) {
        // RC-5: route to the OWNER of the active session via `route()`/`peer_for`.
        // A roam-owned chat (`roam:<label>:<id>` active session) must be steered
        // through its peer — the old code always hit `current_conn()`, injecting
        // into the wrong conversation while a roam peer owned the chat.
        // The DISPLAYED chat, whichever connection owns it. Reading the main
        // connection's bound id steered the wrong session while a peer owned
        // the screen (and reported "no session" on a roam-only client).
        let Some(active) = self.active_session() else {
            // No wire at all: nothing to steer, and no user action to report.
            if spine::current_conn().is_none() {
                return;
            }
            // Desktop parity: steering without a bound session is a user-visible failure.
            self.listener.on_error(
                "_goose/unstable/session/steer".to_string(),
                "not ready — no session".to_string(),
            );
            return;
        };
        let Some(conn) = self.route(&active) else {
            // The active session resolved to no live connection: refuse cleanly
            // rather than inject into a stale/absent conversation.
            self.listener.on_error(
                "_goose/unstable/session/steer".to_string(),
                "not ready — no connection".to_string(),
            );
            return;
        };
        self.call(
            &*conn,
            "_goose/unstable/session/steer",
            json!({
                "sessionId": active,
                "prompt": [{"type": "text", "text": text}],
                "expectedRunId": expected_run_id,
            }),
        );
    }

    /// Export a session transcript; the payload arrives on `on_export`.
    pub fn export_session(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/session/export", json!({"sessionId": session_id}))
        {
            let data = result.get("data").and_then(Value::as_str).unwrap_or_default();
            self.listener.on_export(data.to_string());
        }
    }

    /// Cheap metadata probe (`{session}` with `updatedAt` + `_meta.messageCount`), used by
    /// resync and resume-cwd resolution; surfaces as `on_session_probe`.
    pub fn session_info(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/session/info", json!({"sessionId": session_id}))
        {
            let session = result.get("session");
            let updated_at =
                session.and_then(|s| s.get("updatedAt")).and_then(Value::as_str).unwrap_or_default();
            let message_count = session
                .and_then(|s| s.get("_meta"))
                .and_then(|m| m.get("messageCount"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            self.listener.on_session_probe(session_id, updated_at.to_string(), message_count);
        }
    }

    /// What fills this chat's context window if it were prompted right now
    /// (`_goose/unstable/context/report`, goose ≥1.58). The server attributes every
    /// token of the NEXT request — system prompt, each extension's instructions,
    /// hints, tool definitions per extension, turn context, the compaction summary
    /// and the conversation by message kind — and makes no model call.
    ///
    /// Quiet on failure on purpose: a server older than 1.58 answers "method not
    /// found", which is not worth telling the user about because they tapped a
    /// donut. No event means the UI keeps what it already shows.
    pub fn context_report(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        // Quiet to the USER, not to the log: a failure here is either "this server is
        // older than 1.58" (fine, the panel keeps what it had) or a real fault worth
        // seeing — and swallowing it made a peer that never answered indistinguishable
        // from one that answered instantly with nothing.
        match self.rpc_ready(
            &*conn,
            "_goose/unstable/context/report",
            json!({ "sessionId": session_id }),
        ) {
            Ok(report) => self.listener.on_context_report(session_id, report.to_string()),
            Err(error) => eprintln!("grouse-core: context report for {session_id} failed: {error}"),
        }
    }

    pub fn session_project(&self, session_id: String, project_id: Option<String>) {
        let Some(conn) = self.route(&session_id) else { return };
        if !conn.supports_tags() || !self.metadata_enabled() {
            self.listener.on_error(
                "_goose/unstable/session/project/update".to_string(),
                "project association requires proven Grouse tags and grouse-tools".to_string(),
            );
            return;
        }
        let label = self.project_owner_label(&session_id);
        let raw_session_id = if label.is_empty() {
            session_id.clone()
        } else {
            let prefix = format!("roam:{label}:");
            session_id
                .strip_prefix(&prefix)
                .unwrap_or(&session_id)
                .to_string()
        };
        let (tool, arguments) = match project_id {
            Some(project) => (
                "session_tag_set",
                json!({"sessionId": raw_session_id, "key": "grouse.project", "value": project}),
            ),
            None => (
                "session_tag_delete",
                json!({"sessionId": raw_session_id, "key": "grouse.project"}),
            ),
        };
        match self.metadata_tool_call_inner(session_id, tool.to_string(), arguments) {
            Ok((_, false)) => {}
            Ok((text, true)) => self.listener.on_error(
                "_goose/unstable/session/project/update".to_string(),
                text,
            ),
            Err(text) => self.listener.on_error(
                "_goose/unstable/session/project/update".to_string(),
                text,
            ),
        }
        self.relist_projects(&*conn);
        if let Some(core) = self.owner_core() {
            core.list_sessions();
        }
    }

    // -----------------------------------------------------------------------
    // Tools & extensions
    // -----------------------------------------------------------------------

    /// Enable the project memory/instructions path for direct GrouseUnstable calls.
    pub fn set_projects_enabled(&self, enabled: bool) {
        self.projects_enabled.store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    /// Set the effective project gate from the client's three switches. The
    /// low-level `set_projects_enabled` remains for tests and direct core users;
    /// clients use this combined form so a disabled master/tools switch cannot
    /// be bypassed by a stale project flag.
    pub fn set_project_gates(&self, features: bool, grouse_tools: bool, projects: bool) {
        self.projects_enabled.store(
            features && grouse_tools && projects,
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    pub fn projects_enabled(&self) -> bool {
        self.projects_enabled.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn metadata_enabled(&self) -> bool {
        if let Some(core) = self.owner_core() {
            core.features() && core.grouse_tools_enabled()
        } else {
            // Standalone shims and tests use the project gate as their metadata
            // gate; real clients use the master Grouse/tools switches instead,
            // so project organization does not depend on the memory editor toggle.
            self.projects_enabled()
        }
    }

    pub fn project_memory_read(&self, session_id: String, project_id: String, key: String) {
        self.project_tool_call(
            session_id,
            "project_memory_read".to_string(),
            json!({"projectId": project_id, "key": key}),
        );
    }

    pub fn project_memory_update(
        &self,
        session_id: String,
        project_id: String,
        key: String,
        value: String,
        expected_version: Option<u64>,
    ) {
        let mut arguments = json!({"projectId": project_id, "key": key, "value": value});
        if let Some(version) = expected_version {
            arguments["expectedVersion"] = json!(version);
        }
        self.project_tool_call(session_id, "project_memory_update".to_string(), arguments);
    }

    pub fn project_instructions_read(&self, session_id: String, project_id: String) {
        self.project_tool_call(
            session_id,
            "project_instructions_read".to_string(),
            json!({"projectId": project_id}),
        );
    }

    pub fn project_instructions_update(
        &self,
        session_id: String,
        project_id: String,
        content: String,
        expected_version: Option<u64>,
    ) {
        let mut arguments = json!({"projectId": project_id, "content": content});
        if let Some(version) = expected_version {
            arguments["expectedVersion"] = json!(version);
        }
        self.project_tool_call(session_id, "project_instructions_update".to_string(), arguments);
    }

    /// List the session's active tools (`extension__tool` names); surfaces as `on_tools`.
    pub fn list_tools(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if !self.require_bound_session(&*conn, &session_id, "_goose/unstable/tools/list") {
            return;
        }
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/tools/list", json!({"sessionId": session_id}))
        {
            let tools = result.get("tools").cloned().unwrap_or(Value::Null);
            self.listener.on_tools(session_id, tools.to_string());
        }
    }

    /// List the session's extensions; surfaces as `on_session_extensions`.
    pub fn session_extensions_list(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if !self.require_bound_session(
            &*conn,
            &session_id,
            "_goose/unstable/session/extensions/list",
        ) {
            return;
        }
        if let Some(result) = self.call(
            &*conn,
            "_goose/unstable/session/extensions/list",
            json!({"sessionId": session_id}),
        ) {
            let extensions = result.get("extensions").cloned().unwrap_or(Value::Null);
            self.listener.on_session_extensions(session_id, extensions.to_string());
        }
    }

    /// The extension CATALOG of the server that OWNS `session_id`; surfaces as
    /// `on_extension_catalog`.
    ///
    /// This is the third list of the same family, and the difference is who answers:
    /// `session_extensions_list` is the chat's own lease (what it HAS), `list_global_extensions`
    /// is the MAIN connection's config.yaml (what the settings screen edits), and this one is
    /// `config/extensions/list` asked ON THE SESSION'S OWN CONNECTION — so a roam chat gets the
    /// PEER's catalog. Without it the sheet could only ever show what a chat already has, and an
    /// extension the chat lacks (a stale lease from a restart, say) could not be seen, let alone
    /// added: `config/extensions/list` takes no session id, so the shim would ask the main
    /// connection, where a phone talking only to a peer has none.
    ///
    /// Silent when nothing is connected (the sheet is empty either way); a peer that is known
    /// but down surfaces the transport's own error, which is the honest answer.
    pub fn extension_catalog(&self, session_id: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/config/extensions/list", json!({}))
        {
            let extensions = result.get("extensions").cloned().unwrap_or(Value::Null);
            self.listener.on_extension_catalog(session_id, extensions.to_string());
        }
    }

    /// Enable an extension for THIS session. The add reply is the moment the session's tool
    /// set is current, so refresh tools + session extensions from here (desktop behavior).
    pub fn session_extensions_add(&self, session_id: String, extension: String) {
        let Ok(extension) = serde_json::from_str::<Value>(&extension) else {
            // The UI waits for a re-list after an add. A bad payload never
            // reaches the server, so without an explicit error it waits forever.
            self.listener.on_error(
                "_goose/unstable/session/extensions/add".to_string(),
                "invalid extension JSON".to_string(),
            );
            return;
        };
        let Some(conn) = self.route(&session_id) else { return };
        if !self.require_bound_session(&*conn, &session_id, "_goose/unstable/session/extensions/add")
        {
            return;
        }
        if self
            .call(
                &*conn,
                "_goose/unstable/session/extensions/add",
                json!({"sessionId": session_id, "extension": extension}),
            )
            .is_none()
        {
            // The add failed and `call` already reported it. The re-lists are
            // CONSEQUENCES: firing them would report the same failure twice more,
            // which is how one toggle produced three popups (grouse#20).
            return;
        }
        self.relist_tools(&*conn, &session_id);
        self.relist_session_extensions(&*conn, &session_id);
    }

    /// Remove an extension from THIS session, identified by its `extensionKey`
    /// (the key session/extensions/list reports and config/extensions/list calls
    /// `configKey` — NOT the display name: "Extension Manager" is keyed
    /// `extensionmanager`). Goose renamed the param from `name` to
    /// `extensionKey` and now rejects the old shape outright.
    /// The paired add re-lists (desktop behavior).
    pub fn session_extensions_remove(&self, session_id: String, extension_key: String) {
        let Some(conn) = self.route(&session_id) else { return };
        if !self.require_bound_session(
            &*conn,
            &session_id,
            "_goose/unstable/session/extensions/remove",
        ) {
            return;
        }
        self.call(
            &*conn,
            "_goose/unstable/session/extensions/remove",
            json!({"sessionId": session_id, "extensionKey": extension_key_of(&extension_key)}),
        );
    }

    /// List GLOBAL extension defaults (config.yaml); surfaces as `on_extensions`.
    pub fn list_global_extensions(&self) {
        let Some(conn) = self.main_conn() else { return };
        self.relist_global_extensions(&*conn);
    }

    /// Toggle a GLOBAL extension by its config KEY (the `configKey` from
    /// `config/extensions/list` — goose renamed the wire param from `name` to
    /// `configKey` and rejects the old shape). Re-lists so the UI reflects the
    /// new enabled state.
    pub fn set_extension_enabled(&self, config_key: String, enabled: bool) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/extensions/set-enabled",
            json!({"configKey": config_key, "enabled": enabled}),
        );
        self.relist_global_extensions(&*conn);
    }

    /// Add a GLOBAL extension (defaults for NEW sessions); re-lists.
    pub fn add_extension(&self, extension: String, enabled: bool) {
        let Ok(extension) = serde_json::from_str::<Value>(&extension) else {
            self.listener.on_error(
                "_goose/unstable/config/extensions/add".to_string(),
                "invalid extension JSON".to_string(),
            );
            return;
        };
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/extensions/add",
            json!({"extension": extension, "enabled": enabled}),
        );
        self.relist_global_extensions(&*conn);
    }

    /// One-click install of the SAME release's grouse-tools on the connected
    /// server. `/usr/bin/env` is absolute (the ACP schema refuses a bare `uvx`)
    /// and finds uvx on the server's PATH. The git subdirectory spec pins the
    /// package to this client's release tag; no floating main-branch install.
    pub fn install_grouse_tools_stdio(&self) {
        let spec = format!(
            "git+https://github.com/ccgauvin94/grouse.git@v{}#subdirectory=server/grouse-tools",
            crate::version::GROUSE_VERSION,
        );
        let extension = json!({
            "type": "mcp",
            "server": {
                "type": "stdio",
                "name": "grouse-tools",
                "command": "/usr/bin/env",
                "args": ["uvx", "--from", spec, "grouse-tools"],
            },
            "description": "Grouse: files, notifications, ask_user, My Day and threads",
            "timeout": 300,
            "env": [{"name": "ASSISTANT_STATE_URL", "value": "http://assistant-state:8765"}],
            "envKeys": ["ASSISTANT_STATE_TOKEN", "GOOSE_SERVER__SECRET_KEY"],
        });
        self.add_extension(extension.to_string(), true);
    }

    // -----------------------------------------------------------------------
    // Sources (projects + skills)
    // -----------------------------------------------------------------------

    /// List projects or skills (`sources/list` backs both; the reply carries no tag, so the
    /// handler branches on the requested `source_type`). Surfaces as `on_projects` /
    /// `on_skills`.
    pub fn sources_list(&self, source_type: String) {
        let Some(conn) = self.main_conn() else { return };
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/sources/list", json!({"type": source_type}))
        {
            let mut sources = result.get("sources").cloned().unwrap_or(Value::Null);
            if source_type == "project" {
                if let Some(core) = self.owner_core() {
                    core.note_project_catalog();
                }
                // The assistant's own project is not one of the user's groups: its
                // sessions are hidden from every chat list (session.rs), so surfacing
                // the project would paint an empty group with no way into it.
                if let Some(list) = sources.as_array_mut() {
                    list.retain(|p| {
                        !p.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| {
                                n.trim().eq_ignore_ascii_case(crate::session::ASSISTANT_PROJECT)
                            })
                    });
                }
            }
            let sources = sources.to_string();
            if source_type == "skill" {
                self.listener.on_skills(sources);
            } else {
                self.listener.on_projects(sources);
            }
        }
    }

    /// Create a project or skill (`target.scope: "global"`); re-lists the touched family.
    pub fn sources_create(
        &self,
        source_type: String,
        name: String,
        description: String,
        content: String,
    ) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/sources/create",
            json!({
                "type": source_type,
                "name": name,
                "description": description,
                "content": content,
                "target": {"scope": "global"},
            }),
        );
        self.relist_sources(&*conn, &source_type);
    }

    /// Delete a project or skill by its source PATH; re-lists the touched family.
    pub fn sources_delete(&self, source_type: String, path: String) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/sources/delete",
            json!({"type": source_type, "path": path}),
        );
        self.relist_sources(&*conn, &source_type);
    }

    /// Update a project or skill (whole-source replace); re-lists the touched family.
    pub fn sources_update(
        &self,
        source_type: String,
        path: String,
        name: String,
        description: String,
        content: String,
    ) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/sources/update",
            json!({
                "type": source_type,
                "path": path,
                "name": name,
                "description": description,
                "content": content,
            }),
        );
        self.relist_sources(&*conn, &source_type);
    }

    // -----------------------------------------------------------------------
    // Config & models
    // -----------------------------------------------------------------------

    /// Read all non-secret global config.yaml values; one `on_config_value(key, value)` per
    /// entry. Goose's `ConfigReadAllResponse` is `{config: {key: value}}`; every key and
    /// value comes from the server, in key order for a stable UI paint. A reply without an
    /// object `config` yields no events — nothing is inferred or invented locally.
    pub fn config_read_all(&self) {
        let Some(conn) = self.main_conn() else { return };
        if let Some(result) = self.call(&*conn, "_goose/unstable/config/read-all", json!({})) {
            let Some(config) = result.get("config").and_then(Value::as_object) else { return };
            let mut keys: Vec<_> = config.keys().collect();
            keys.sort();
            for key in keys {
                self.listener.on_config_value(key.clone(), config_value_string(config.get(key)));
            }
        }
    }

    /// Read one global config.yaml value; surfaces as `on_config_value(key, value)`.
    ///
    /// Goose's `ConfigReadResponse` carries ONLY `value` — there is no `key` to
    /// read back. The requested key is the one the UI matched against, so it is
    /// echoed unchanged; a reply that tried to name a key is not authoritative.
    /// `is_secret` asks goose for the secret store; it returns a masked value.
    /// The explicit variant namespaces the emitted key (`config:` / `secret:`)
    /// because the callback has no secret flag. Legacy `config_read` keeps the
    /// BARE key: provider pickers have matched on it since the first release.
    pub fn config_read_ex(&self, key: String, is_secret: bool) {
        let Some(conn) = self.main_conn() else { return };
        if let Some(result) = self.call(
            &*conn,
            "_goose/unstable/config/read",
            json!({"key": key.clone(), "isSecret": is_secret}),
        ) {
            let value = config_value_string(result.get("value"));
            let emitted = if is_secret {
                format!("secret:{key}")
            } else {
                format!("config:{key}")
            };
            self.listener.on_config_value(emitted, value);
        }
    }

    pub fn config_read(&self, key: String) {
        let Some(conn) = self.main_conn() else { return };
        if let Some(result) =
            self.call(&*conn, "_goose/unstable/config/read", json!({"key": key.clone(), "isSecret": false}))
        {
            let value = config_value_string(result.get("value"));
            self.listener.on_config_value(key, value);
        }
    }

    /// Upsert one global config.yaml value (new sessions only). The reply is empty; nothing
    /// to reflect — the caller re-reads if it wants confirmation (desktop behavior).
    pub fn config_upsert_ex(&self, key: String, value: String, is_secret: bool) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/upsert",
            json!({"key": key, "value": value, "isSecret": is_secret}),
        );
    }

    pub fn config_upsert(&self, key: String, value: String) {
        self.config_upsert_ex(key, value, false);
    }

    /// Remove one global config.yaml value. The reply is empty; the caller re-reads if it
    /// wants confirmation.
    pub fn config_remove(&self, key: String, is_secret: bool) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/remove",
            json!({"key": key, "isSecret": is_secret}),
        );
    }

    // -----------------------------------------------------------------------
    // One ENDPOINT's config (gh #49: a per-endpoint advisor model)
    // -----------------------------------------------------------------------

    /// Read one key from ONE endpoint's config (`""` = Main). Surfaces on the same
    /// `on_config_value` event as the global read — the caller asks for one endpoint at
    /// a time, so there is nothing to disambiguate.
    pub fn config_read_for(&self, peer: String, key: String, is_secret: bool) {
        let Some(conn) = self.conn_for(&peer) else { return };
        if let Some(result) = self.call(
            &*conn,
            "_goose/unstable/config/read",
            json!({"key": key.clone(), "isSecret": is_secret}),
        ) {
            let value = config_value_string(result.get("value"));
            let emitted = if is_secret {
                format!("secret:{key}")
            } else {
                format!("config:{key}")
            };
            self.listener.on_config_value(emitted, value);
        }
    }

    /// Write one key into ONE endpoint's config (`""` = Main).
    pub fn config_upsert_for(&self, peer: String, key: String, value: String, is_secret: bool) {
        let Some(conn) = self.conn_for(&peer) else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/upsert",
            json!({"key": key, "value": value, "isSecret": is_secret}),
        );
    }

    /// Delete one key from ONE endpoint's config (`""` = Main). This is how "server
    /// default" is expressed: delete the key, never write an empty string.
    pub fn config_remove_for(&self, peer: String, key: String, is_secret: bool) {
        let Some(conn) = self.conn_for(&peer) else { return };
        self.call(
            &*conn,
            "_goose/unstable/config/remove",
            json!({"key": key, "isSecret": is_secret}),
        );
    }

    /// Live model list for a provider; surfaces as `on_supported_models(provider, models)`.
    pub fn supported_models(&self, provider: String) {
        let Some(conn) = self.main_conn() else { return };
        if let Some(result) = self.call(
            &*conn,
            "_goose/unstable/providers/supported-models/list",
            json!({"providerId": provider}),
        ) {
            let provider = result.get("providerId").and_then(Value::as_str).unwrap_or_default();
            let models = result.get("models").cloned().unwrap_or(Value::Null);
            self.listener.on_supported_models(provider.to_string(), models.to_string());
        }
    }

    /// The server's provider inventory; surfaces as `on_providers(json)`.
    ///
    /// This is the authority on which providers exist, which are usable, and what
    /// models each one has — `configured` and per-provider `models` come straight
    /// from goose. The app previously carried its own provider list and its own
    /// idea of which were set up; both are the server's to know, and both drifted.
    /// An empty `providerIds` asks for everything.
    ///
    /// This only READS goose's saved inventory. Use [`Self::providers_refresh`] when a
    /// picker opens: goose normally refreshes the inventory on session init/config
    /// changes, not when this call is made.
    pub fn providers_list(&self) {
        let Some(conn) = self.main_conn() else { return };
        self.read_providers(&*conn);
    }

    /// Ask goose to refresh every provider's saved model inventory from the provider
    /// APIs (`_goose/unstable/providers/inventory/refresh`), then read the updated
    /// inventory on `on_providers`. This is what makes a model added on a provider
    /// visible without waiting for the next session/config-driven refresh.
    ///
    /// Best effort: a server that predates the refresh method answers an error, and
    /// that error is ignored so the cached inventory still paints instead of the
    /// pincher going blank. A transport failure surfaces on the list call that
    /// follows.
    pub fn providers_refresh(&self) {
        let Some(conn) = self.main_conn() else { return };
        self.refresh_providers(&*conn);
        self.read_providers(&*conn);
    }

    /// ONE endpoint's provider inventory (`""` = Main), for a setting scoped to that
    /// endpoint — the advisor model picker on a roam endpoint's page (grouse#49/#63).
    ///
    /// Its own callback rather than `on_providers`: the main inventory belongs to shared
    /// screens, and filing a peer's answer there would repaint them with another box's
    /// providers. An unknown/offline label answers `on_error("peer:<label>")` and nothing
    /// else (see `conn_for`).
    pub fn providers_list_for(&self, peer: String) {
        let Some(conn) = self.conn_for(&peer) else { return };
        self.read_peer_providers(&peer, &*conn);
    }

    /// ONE endpoint's provider inventory, refreshed from the provider APIs first (see
    /// [`Self::providers_refresh`]); answers on `on_peer_providers`, never `on_providers`.
    pub fn providers_refresh_for(&self, peer: String) {
        let Some(conn) = self.conn_for(&peer) else { return };
        self.refresh_providers(&*conn);
        self.read_peer_providers(&peer, &*conn);
    }

    // -----------------------------------------------------------------------
    // MCP-App resources
    // -----------------------------------------------------------------------

    /// Fetch an MCP-App HTML template. The `app_key` mirrors the desktop's
    /// `extension|uri` convention so the UI can match the bubble that asked for it.
    /// A failed fetch clears the in-flight marker with empty html (never an error bubble).
    pub fn resources_read(&self, session_id: String, uri: String, extension: String) {
        let Some(conn) = self.route(&session_id) else { return };
        let app_key = format!("{extension}|{uri}");
        match self.rpc_ready(
            &*conn,
            "_goose/unstable/resources/read",
            json!({"sessionId": session_id, "uri": uri, "extensionName": extension}),
        ) {
            Ok(result) => {
                let mut html = String::new();
                if let Some(contents) =
                    result.get("result").and_then(|r| r.get("contents")).and_then(Value::as_array)
                {
                    for entry in contents {
                        if let Some(text) = entry.get("text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                html = text.to_string();
                                break;
                            }
                        }
                    }
                }
                self.listener.on_app_resource(app_key, html);
            }
            Err(_) => self.listener.on_app_resource(app_key, String::new()),
        }
    }

    // -----------------------------------------------------------------------
    // Recipes
    // -----------------------------------------------------------------------

    /// List saved recipes; surfaces as `on_recipes`.
    pub fn recipes_list(&self) {
        let Some(conn) = self.main_conn() else { return };
        self.relist_recipes(&*conn);
    }

    /// Schedule a recipe (`cron_schedule` omitted → explicit null = unschedule); re-lists
    /// schedules AND recipes (a schedule row appears/disappears in both).
    pub fn recipes_schedule(&self, id: String, cron_schedule: Option<String>) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/recipes/schedule",
            json!({"id": id, "cron_schedule": cron_schedule}),
        );
        self.relist_schedules(&*conn);
        self.relist_recipes(&*conn);
    }

    /// Overwrite a saved recipe; `recipe` must be a COMPLETE recipe DTO (the UI edits the
    /// raw listed shape — anything modelled would silently drop fields); re-lists.
    pub fn recipes_save(&self, id: String, recipe: String) {
        let Ok(recipe) = serde_json::from_str::<Value>(&recipe) else { return };
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/recipes/save",
            json!({"id": id, "recipe": recipe}),
        );
        self.relist_recipes(&*conn);
    }

    /// Delete a recipe; re-lists.
    pub fn recipes_delete(&self, id: String) {
        let Some(conn) = self.main_conn() else { return };
        self.call(&*conn, "_goose/unstable/recipes/delete", json!({"id": id}));
        self.relist_recipes(&*conn);
    }

    // -----------------------------------------------------------------------
    // Schedules
    // -----------------------------------------------------------------------

    /// List schedule jobs; surfaces as `on_schedules`.
    pub fn schedules_list(&self) {
        let Some(conn) = self.main_conn() else { return };
        self.relist_schedules(&*conn);
    }

    /// Pause a job; re-lists.
    pub fn schedules_pause(&self, schedule_id: String) {
        self.schedule_mutation("pause", schedule_id);
    }

    /// Unpause a job; re-lists.
    pub fn schedules_unpause(&self, schedule_id: String) {
        self.schedule_mutation("unpause", schedule_id);
    }

    /// Run a job now. This BLOCKS server-side for the whole run — the caller must not run it
    /// on the UI thread (desktop's own warning).
    pub fn schedules_run_now(&self, schedule_id: String) {
        self.schedule_mutation("run-now", schedule_id);
    }

    /// Delete a job; re-lists.
    pub fn schedules_delete(&self, schedule_id: String) {
        self.schedule_mutation("delete", schedule_id);
    }

    /// Change a job's cron (recipe content is untouched); re-lists.
    pub fn schedules_update(&self, schedule_id: String, cron: String) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            "_goose/unstable/schedules/update",
            json!({"scheduleId": schedule_id, "cron": cron}),
        );
        self.relist_schedules(&*conn);
    }

    // -----------------------------------------------------------------------
    // Working dir & direct tools
    // -----------------------------------------------------------------------

    /// Sanctioned working-directory rewrite for a session (Android-only wire method).
    /// Optimistic: nothing to reflect on the reply.
    pub fn working_dir_update(&self, session_id: String, dir: String) {
        let Some(conn) = self.route(&session_id) else { return };
        let result = self.call(
            &*conn,
            "_goose/unstable/session/working-dir/update",
            json!({"sessionId": session_id.clone(), "workingDir": dir.clone()}),
        );
        if result.is_some() {
            conn.working_dir_updated(&session_id, &dir);
        }
    }

    /// DEPRECATED: use [`Self::tools_call_named`].
    ///
    /// Goose's `ToolsCallRequest` REQUIRES `extensionName`; this three-argument
    /// shape has no way to supply it and every call was rejected as invalid
    /// params. It stays on the contract so existing clients keep compiling, but
    /// it now fails LOUDLY on `on_tool_result` instead of silently sending a
    /// request the server throws away (which left clients' reply FIFO wedged).
    pub fn tools_call(&self, session_id: String, _name: String, _args: String) {
        // Disconnected is a silent no-op on the whole shim (CONTRACT §1, pinned
        // by grouse-unstable); answer loudly only when a wire exists to call.
        if self.route(&session_id).is_none() {
            return;
        }
        self.listener.on_tool_result("extensionName is required".to_string(), true);
    }

    /// Invoke a tool DIRECTLY — no model turn, deterministic. `extension_name`
    /// is goose's REQUIRED `extensionName` field (e.g. `shell` for
    /// `shell__run`); the concatenated text content blocks (or the error text)
    /// arrive on `on_tool_result`, with the reply's `isError` flag propagated.
    pub fn tools_call_named(
        &self,
        session_id: String,
        extension_name: String,
        name: String,
        args: String,
    ) {
        // The no-connection path stays a SILENT no-op by contract (CONTRACT
        // §1, pinned by grouse-unstable), so resolve the owner before any
        // local error emission. A malformed-args call can never get a server
        // reply, and clients FIFO a reply to every tools_call — answer it here.
        let Some(conn) = self.route(&session_id) else { return };
        let Ok(args) = serde_json::from_str::<Value>(&args) else {
            self.listener
                .on_tool_result("tools/call: arguments were not valid JSON".into(), true);
            return;
        };
        if extension_name.trim().is_empty() {
            self.listener.on_tool_result("extensionName is required".to_string(), true);
            return;
        }
        match self.rpc_ready(
            &*conn,
            "_goose/unstable/tools/call",
            json!({
                "sessionId": session_id,
                "extensionName": extension_name,
                "name": name,
                "arguments": args,
            }),
        ) {
            Ok(result) => {
                let (text, is_error, _) = parse_tool_call_reply(&result);
                self.listener.on_tool_result(text, is_error);
            }
            Err(e) => self.listener.on_tool_result(format!("{e}"), true),
        }
    }

    // -----------------------------------------------------------------------
    // Dictation (speech-to-text)
    // -----------------------------------------------------------------------

    /// Which dictation providers the server has configured; surfaces as
    /// `on_dictation_config` (raw JSON map, the shim's list-reply convention).
    pub fn dictation_config(&self) {
        let Some(conn) = self.control_conn() else { return };
        if let Some(result) = self.call(&*conn, "_goose/unstable/dictation/config", json!({})) {
            let providers = result.get("providers").cloned().unwrap_or(Value::Null);
            self.listener.on_dictation_config(providers.to_string());
        }
    }

    /// Transcribe one base64 audio clip through a dictation provider
    /// (`openai` / `groq` / `elevenlabs` / `local` / `model`); the text arrives on
    /// `on_transcript`. goose's dictation is one-shot — the clip is the whole
    /// utterance, `mime_type` one of `audio/wav|webm|mp4|m4a|mpeg` — so this is a
    /// blocking round-trip (STT decode + provider). Call it off the UI thread.
    pub fn dictation_transcribe(&self, audio: String, mime_type: String, provider: String) {
        let Some(conn) = self.control_conn() else { return };
        if let Some(result) = self.call(
            &*conn,
            "_goose/unstable/dictation/transcribe",
            json!({ "audio": audio, "mimeType": mime_type, "provider": provider }),
        ) {
            let text = result.get("text").and_then(Value::as_str).unwrap_or_default();
            self.listener.on_transcript(text.to_string());
        }
    }

    // -----------------------------------------------------------------------
    // Server-request answers (CONTRACT §5)
    // -----------------------------------------------------------------------

    /// Answer ONE pending `recipe/request-params` request, keyed by the
    /// `request_id` delivered with `on_recipe_params`. A stale or unknown id
    /// fails instead of answering a different form. `values` is JSON mapping
    /// key → string.
    pub fn respond_recipe_params(&self, request_id: String, action: String, values: String) {
        // No connection check: the request is parked in a table and the answer goes to its
        // waiter. A roam-only client has no main wire, and this guard silently dropped every
        // recipe form it was shown.
        if !spine::answer_request(
            PendingRequest::RecipeParams,
            &request_id,
            Self::recipe_params_answer(&action, &values),
            self.responder_owner(),
        ) {
            // Disconnected with no waiter left: the shim's no-op contract. Connected (on ANY
            // wire) an unknown id is a real error — a stale form was answered.
            if spine::current_conn().is_none() && spine::any_peer().is_none() {
                return;
            }
            self.listener.on_error(
                "_goose/unstable/session/recipe/request-params".to_string(),
                format!("no pending recipe form for request {request_id}"),
            );
        }
    }

    /// Answer ONE pending `elicitation/create` request: `accept` with a content
    /// object, `decline` / `cancel` without one. The id comes from
    /// `on_elicitation`; a stale id fails without touching another request.
    pub fn respond_elicitation(&self, request_id: String, action: String, content: String) {
        // As `respond_recipe_params`: parked requests are connection-agnostic.
        if !spine::answer_request(
            PendingRequest::Elicitation,
            &request_id,
            Self::elicitation_answer(&action, &content),
            self.responder_owner(),
        ) {
            if spine::current_conn().is_none() && spine::any_peer().is_none() {
                return;
            }
            self.listener.on_error(
                "elicitation/create".to_string(),
                format!("no pending elicitation for request {request_id}"),
            );
        }
    }
}

impl GrouseUnstable {
    fn project_owner_label(&self, session_id: &str) -> String {
        session_id
            .strip_prefix("roam:")
            .and_then(|rest| rest.split(':').next())
            .unwrap_or("")
            .to_string()
    }

    fn project_fail(&self, label: &str) {
        self.project_sessions.lock().remove(label);
        self.project_backoff
            .lock()
            .insert(label.to_string(), std::time::Instant::now());
    }

    fn project_ready(&self, label: &str) -> bool {
        let mut backoff = self.project_backoff.lock();
        match backoff.get(label).copied() {
            Some(at) if at.elapsed() < crate::HIDDEN_RETRY_AFTER => false,
            Some(_) => {
                backoff.remove(label);
                true
            }
            None => true,
        }
    }

    /// Get or create the hidden auto-mode session used for deterministic project calls.
    fn project_wire(&self, conn: &dyn RpcConn, label: &str) -> Result<String, String> {
        if !conn.is_ready() || !conn.supports_goose() {
            self.project_sessions.lock().remove(label);
            return Err("grouse-tools requires a Goose-compatible endpoint".to_string());
        }
        if let Some(wire) = self.project_sessions.lock().get(label).cloned() {
            return Ok(wire);
        }
        if !self.project_ready(label) {
            return Err("the project host session failed moments ago; retrying shortly".to_string());
        }
        let reply = conn
            .rpc("session/new", crate::tasks::new_session_params("/"))
            .map_err(|error| {
                self.project_fail(label);
                error.to_string()
            })?;
        let wire = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                self.project_fail(label);
                "session/new returned no session id".to_string()
            })?;
        if let Err(error) = conn.rpc(
            "session/set_mode",
            crate::tasks::set_mode_params(&wire, "auto"),
        ) {
            self.project_fail(label);
            return Err(error.to_string());
        }
        self.project_sessions
            .lock()
            .insert(label.to_string(), wire.clone());
        Ok(wire)
    }

    fn tool_call_inner(
        &self,
        session_id: String,
        tool: String,
        arguments: Value,
        group: crate::grouse_tools::ToolGroup,
    ) -> Result<(String, bool), String> {
        let allowed = match group {
            crate::grouse_tools::ToolGroup::Projects => self.projects_enabled(),
            crate::grouse_tools::ToolGroup::Metadata => self.metadata_enabled(),
            _ => true,
        };
        if !allowed {
            return Err("project tools are disabled".to_string());
        }
        let conn = self.route(&session_id).ok_or_else(|| "not connected".to_string())?;
        let label = self.project_owner_label(&session_id);
        let wire = self.project_wire(&*conn, &label)?;
        let params = crate::grouse_tools::params(&wire, group, &tool, arguments);
        match self.rpc_ready(&*conn, "_goose/unstable/tools/call", params) {
            Ok(reply) => {
                let (text, is_error, _) = parse_tool_call_reply(&reply);
                // A tool-level error is a valid RPC response (for example a CAS
                // conflict or an authorization denial). Keep the hidden host;
                // only transport failures below evict it and start backoff.
                Ok((text, is_error))
            }
            Err(error) => {
                self.project_fail(&label);
                Err(error.to_string())
            }
        }
    }

    fn project_tool_call_inner(
        &self,
        session_id: String,
        tool: String,
        arguments: Value,
    ) -> Result<(String, bool), String> {
        self.tool_call_inner(
            session_id,
            tool,
            arguments,
            crate::grouse_tools::ToolGroup::Projects,
        )
    }

    fn metadata_tool_call_inner(
        &self,
        session_id: String,
        tool: String,
        arguments: Value,
    ) -> Result<(String, bool), String> {
        self.tool_call_inner(
            session_id,
            tool,
            arguments,
            crate::grouse_tools::ToolGroup::Metadata,
        )
    }

    fn project_tool_call(&self, session_id: String, tool: String, arguments: Value) {
        match self.project_tool_call_inner(session_id, tool, arguments) {
            Ok((text, is_error)) => self.listener.on_tool_result(text, is_error),
            Err(text) => self.listener.on_tool_result(text, true),
        }
    }

    /// Synchronous variant for thin desktop clients running on the core worker.
    /// The JSON envelope keeps transport errors distinct from tool errors.
    pub fn project_tool_call_sync(
        &self,
        session_id: String,
        tool: String,
        arguments_json: String,
    ) -> String {
        let arguments = match serde_json::from_str::<Value>(&arguments_json) {
            Ok(arguments) => arguments,
            Err(error) => {
                return json!({"ok": false, "error": format!("invalid arguments JSON: {error}")})
                    .to_string();
            }
        };
        match self.project_tool_call_inner(session_id, tool, arguments) {
            Ok((text, is_error)) => json!({"ok": !is_error, "text": text}).to_string(),
            Err(error) => json!({"ok": false, "error": error}).to_string(),
        }
    }

    /// Display chat id for an elicitation request: `elicitation/create` carries its
    /// ACP session scope as a top-level `sessionId` (raw on both wires), so a roam
    /// peer's id needs this client's `roam:<label>:` namespace prefix to be openable.
    fn elicitation_session_id(owner: &SessionOwner, params: &Value) -> String {
        spine::elicitation_session_id(owner, params)
    }

    /// Fan out a server→client request to the listener: recipe-params and
    /// elicitation ride the raw JSON so the UI can render a form (CONTRACT §5).
    /// Both the owning wire and the reply key go with it — the client must
    /// answer this id, never "the latest form" on another connection.
    fn dispatch_server_request(
        listener: &dyn GrouseUnstableListener,
        method: &str,
        owner: SessionOwner,
        request_id: String,
        params: Value,
    ) {
        match method {
            "_goose/unstable/session/recipe/request-params" => {
                let parameters = params.get("parameters").cloned().unwrap_or(Value::Null);
                listener.on_recipe_params(owner, request_id, parameters.to_string());
            }
            "elicitation/create" => {
                let schema = params.get("requestedSchema").cloned().unwrap_or(Value::Null);
                let session_id = Self::elicitation_session_id(&owner, &params);
                listener.on_elicitation(owner, request_id, schema.to_string(), session_id);
            }
            _ => {}
        }
    }

    /// Fan out a goose-custom notification: `status_message` → compaction status,
    /// `message_usage` → per-message tok/s + cost. The desktop tolerates both the
    /// `{update: {...}}` wrapper and the direct/raw form.
    #[cfg(test)]
    fn dispatch_notification(listener: &dyn GrouseUnstableListener, method: &str, params: Value) {
        Self::dispatch_notification_with_active(listener, method, params, spine::active_session());
    }

    fn dispatch_notification_with_active(
        listener: &dyn GrouseUnstableListener,
        method: &str,
        params: Value,
        active_session: Option<String>,
    ) {
        if method != "_goose/unstable/session/update" {
            return;
        }
        // `GooseSessionNotification` carries `sessionId` at the top level, and
        // status/usage are per-session state. Without a gate, a status message
        // from ANY session reached the listener: goose's own scheduled runs
        // (briefings, housekeeping) compact constantly, so an idle client saw
        // the "compacting" spinner light up with no user turn in flight.
        // Gate everything on the DISPLAYED session; a sessionless payload
        // (older servers) passes through untouched.
        let session_id = params.get("sessionId").and_then(Value::as_str).unwrap_or("");
        if !session_id.is_empty() {
            match active_session {
                Some(active) if active == session_id => {}
                // A status/usage update for a backgrounded session is
                // meaningless to the screen it would color; drop it.
                _ => return,
            }
        }
        let update = match params.get("update") {
            Some(Value::Object(_)) => params.get("update").expect("checked above"),
            _ => &params,
        };
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("status_message") => {
                let message = update
                    .get("status")
                    .and_then(|s| s.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !message.is_empty() {
                    listener.on_compaction_status(message.to_string());
                }
            }
            // The context-window update goose sends with every end-of-turn
            // (opposite number of the standard ACP `UsageUpdate`). Roam only
            // transports these custom notifications, so without this branch
            // the context bar NEVER refreshed on a roam peer. The session gate
            // above keeps other chats' numbers off the screen.
            Some("usage_update") => {
                let used = update.get("used").and_then(Value::as_u64).unwrap_or(0);
                let limit = update.get("contextLimit").and_then(Value::as_u64).unwrap_or(0);
                let cost = update.get("accumulatedCost").and_then(Value::as_f64).unwrap_or(0.0);
                if used > 0 || limit > 0 {
                    listener.on_usage(used as i64, limit as i64, cost);
                }
            }
            Some("message_usage") => {
                if let Some(usage) = update.get("usage") {
                    let output_tokens = usage.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
                    let elapsed_ms = usage.get("elapsedMs").and_then(Value::as_u64).unwrap_or(0);
                    let time_to_first_token_ms =
                        usage.get("timeToFirstTokenMs").and_then(Value::as_u64).unwrap_or(0);
                    let cost = usage.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
                    listener.on_message_usage(output_tokens, elapsed_ms, time_to_first_token_ms, cost);
                }
            }
            _ => {}
        }
    }

    /// `{action: <action>, values: <values-json>}` — values default to `{}` when the UI
    /// passed unparseable JSON (the server wants a map, not a string).
    fn recipe_params_answer(action: &str, values: &str) -> Value {
        let values = serde_json::from_str::<Value>(values)
            .unwrap_or_else(|_| Value::Object(Default::default()));
        json!({"action": action, "values": values})
    }

    /// `{action: <action>}` plus `content` when the UI passed one (decline/cancel carry
    /// neither, matching the Android shapes).
    fn elicitation_answer(action: &str, content: &str) -> Value {
        spine::elicitation_answer(action, content)
    }
}

// ---------------------------------------------------------------------------
// Reply helpers: `rpc` + the re-list pattern, one re-list per list family.
// ---------------------------------------------------------------------------

impl GrouseUnstable {
    /// Synchronous RPC boundary for every direct `_goose` call in the shim.
    /// The async handshake path is deliberately separate: project-instruction
    /// setup may run while initialize is still in progress.
    fn rpc_ready(
        &self,
        conn: &dyn RpcConn,
        method: &str,
        params: Value,
    ) -> Result<Value, spine::AcpError> {
        if !conn.is_ready() || !conn.supports_goose() {
            return Err(spine::AcpError::method_not_found().data(format!(
                "{method} requires a Ready Goose connection"
            )));
        }
        conn.rpc(method, params)
    }

    /// Run one RPC; on error emit `on_error(method, message)` and return `None`.
    fn call(&self, conn: &dyn RpcConn, method: &str, params: Value) -> Option<Value> {
        match self.rpc_ready(conn, method, params) {
            Ok(result) => Some(result),
            Err(e) => {
                if conn.is_ready() && conn.supports_goose() {
                    self.listener.on_error(method.to_string(), format!("{e}"));
                }
                None
            }
        }
    }

    /// Ask goose to refresh every provider's saved model inventory from the provider
    /// APIs. Errors stay silent: a server that predates the method (or a refresh that
    /// fails for one provider) must not empty a picker — the list call that follows
    /// still paints whatever inventory goose already has.
    fn refresh_providers(&self, conn: &dyn RpcConn) {
        let _ = self.rpc_ready(
            conn,
            "_goose/unstable/providers/inventory/refresh",
            json!({ "providerIds": [] }),
        );
    }

    /// Read the main provider inventory, stamp credentials and emit `on_providers`.
    fn read_providers(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(
            conn,
            "_goose/unstable/providers/list",
            json!({ "providerIds": [] }),
        ) {
            let entries = result.get("entries").cloned().unwrap_or(Value::Null);
            let entries = self.stamp_has_credentials(conn, entries);
            self.listener.on_providers(entries.to_string());
        }
    }

    /// Read ONE endpoint's provider inventory and emit `on_peer_providers`.
    fn read_peer_providers(&self, peer: &str, conn: &dyn RpcConn) {
        if let Some(result) = self.call(
            conn,
            "_goose/unstable/providers/list",
            json!({ "providerIds": [] }),
        ) {
            let entries = result.get("entries").cloned().unwrap_or(Value::Null);
            let entries = self.stamp_has_credentials(conn, entries);
            self.listener
                .on_peer_providers(peer.trim().to_string(), entries.to_string());
        }
    }

    /// Whether a session-bound call can be attempted at all.
    ///
    /// Goose rejects a session it does not know: `tools/list` and
    /// `session/extensions/add|remove` answer "Resource not found: Session not
    /// found: <id>", while the list pair answers "Internal error: Session not
    /// found". A single user action fans out to three of those, and each one
    /// surfaces its own message — three errors for one toggle, on a chat whose
    /// transcript is still on screen because it was painted from the cache. A
    /// chat can be open with NO session bound: a rejected `session/load` leaves
    /// none (CONTRACT §3.2). Refuse once, naming the real cause, instead of
    /// firing lookups that cannot succeed (grouse#20).
    fn require_bound_session(&self, conn: &dyn RpcConn, session_id: &str, method: &str) -> bool {
        if session_id.is_empty() || conn.active_session_id().is_none() {
            self.listener.on_error(
                method.to_string(),
                "no session open — open a chat first".to_string(),
            );
            return false;
        }
        true
    }

    /// Stamp each inventory entry with `hasCredentials`: whether at least one of the
    /// provider's own config fields is actually set. Goose checks the environment for
    /// secret keys and the goose config for the rest, so an env-configured provider
    /// still counts. Goose's `configured` flag is broader — it also marks local
    /// endpoints and detected CLIs usable with nothing set — so a UI that wants "the
    /// user set this up" needs this stricter signal. Only entries goose already reports
    /// `configured` are probed, so the unconfigured catalog costs nothing.
    fn stamp_has_credentials(&self, conn: &dyn RpcConn, entries: Value) -> Value {
        let Value::Array(list) = entries else { return entries };
        let mut out = Vec::with_capacity(list.len());
        for mut entry in list {
            let configured = entry
                .get("configured")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_credentials = configured
                && entry
                    .get("providerId")
                    .and_then(Value::as_str)
                    .map(|id| self.provider_has_credentials(conn, id))
                    .unwrap_or(false);
            if let Value::Object(map) = &mut entry {
                map.insert("hasCredentials".to_string(), Value::Bool(has_credentials));
            }
            out.push(entry);
        }
        Value::Array(out)
    }

    /// Whether a provider has any config field set. `providers/config/read` returns one
    /// entry per config key with `isSet`; a provider with no config keys (`local`) has
    /// none and reads false. A failed read is treated as "unknown" (true) so a server
    /// that predates the method keeps the `configured`-only behavior instead of hiding
    /// every provider.
    fn provider_has_credentials(&self, conn: &dyn RpcConn, provider_id: &str) -> bool {
        match self.rpc_ready(
            conn,
            "_goose/unstable/providers/config/read",
            json!({ "providerId": provider_id }),
        ) {
            Ok(result) => result
                .get("fields")
                .and_then(Value::as_array)
                .map(|fields| {
                    fields.iter().any(|field| {
                        field
                            .get("isSet")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false),
            Err(_) => true,
        }
    }

    /// The connection for a call that is about the chat on screen: the owner of the
    /// displayed session first, then the main wire, then any peer.
    ///
    /// Only dictation is left here. Everything server-GLOBAL (catalogs, operator config)
    /// goes through [`Self::main_conn`] instead, because routing it through the displayed
    /// chat asked a roam peer for the main server's projects and recipes (gh #43, #50).
    fn owner_main_conn(&self) -> Option<Arc<dyn RpcConn>> {
        let core = self.owner_core()?;
        if let Some(conn) = core.inner.conn.lock().clone() {
            return Some(conn as Arc<dyn RpcConn>);
        }
        let peer = core.inner.peers.lock().first().cloned();
        peer.map(|peer| peer as Arc<dyn RpcConn>)
    }

    fn control_conn(&self) -> Option<Arc<dyn RpcConn>> {
        let displayed = if let Some(core) = self.owner_core() {
            core.inner.hub.displayed_key()
        } else {
            spine::displayed_session()
        };
        if let Some(key) = displayed {
            if let Some(conn) = self.route(&key) {
                return Some(conn);
            }
        }
        self.main_conn()
    }

    /// The MAIN wire, never the chat on screen. Catalogs (projects, skills, recipes,
    /// schedules) and operator config are server-global, Main-scope state: a roam peer
    /// chat being displayed must not redirect them (gh #43, #50).
    ///
    /// The `any_peer` fallback is not a redirect — it answers only when there is NO main
    /// wire at all (a roam-only client, where that peer is the whole server). That is why
    /// a bare `spine::current_conn()` here emptied the provider inventory on a phone
    /// (2026-12-04).
    fn main_conn(&self) -> Option<Arc<dyn RpcConn>> {
        if self.owner_core().is_some() {
            return self.owner_main_conn();
        }
        spine::current_conn().or_else(spine::any_peer)
    }

    /// The connection for ONE named endpoint. `peer == ""` means Main; a label that is
    /// not connected is an ERROR, never a fallback — a setting written to the wrong
    /// server is worse than one not written at all, and a peer that is merely offline
    /// should say so.
    ///
    /// Lives in this (non-uniffi) impl block on purpose: uniffi exports every method in
    /// the annotated block, and an `Arc<dyn RpcConn>` in a signature cannot cross the FFI.
    fn conn_for(&self, peer: &str) -> Option<Arc<dyn RpcConn>> {
        let peer = peer.trim();
        if peer.is_empty() {
            return self.main_conn();
        }
        let conn = if let Some(core) = self.owner_core() {
            core.inner
                .peers
                .lock()
                .iter()
                .find(|candidate| candidate.label() == peer)
                .cloned()
                .map(|candidate| candidate as Arc<dyn RpcConn>)
        } else {
            spine::peer_by_label(peer)
        };
        if conn.is_none() {
            self.listener.on_error(
                format!("peer:{peer}"),
                format!("endpoint '{peer}' is not connected"),
            );
        }
        conn
    }

    /// Resolve the RPC target for a session-bound call: the owning roam peer
    /// (`roam:<label>:` prefix — peer sessions answer their own tool and
    /// extension queries) or the main connection.
    fn active_session(&self) -> Option<String> {
        if let Some(core) = self.owner_core() {
            return core.active_session_id();
        }
        #[cfg(test)]
        if let Some(conn) = self.test_connection.lock().clone() {
            return conn.active_session_id();
        }
        spine::active_session()
    }

    fn responder_owner(&self) -> Option<usize> {
        self.owner_core()
            .map(|core| Arc::as_ptr(&core) as usize)
    }

    fn owner_core(&self) -> Option<Arc<crate::Core>> {
        self.owner.lock().as_ref().and_then(|owner| owner.upgrade())
    }

    fn route(&self, session_id: &str) -> Option<Arc<dyn RpcConn>> {
        if let Some(core) = self.owner_core() {
            if session_id.starts_with(crate::session::ROAM_PREFIX) {
                return core
                    .peer_for_session(session_id)
                    .map(|peer| peer as Arc<dyn RpcConn>);
            }
            return core
                .inner
                .conn
                .lock()
                .clone()
                .map(|conn| conn as Arc<dyn RpcConn>);
        }
        #[cfg(test)]
        if session_id.starts_with(crate::session::ROAM_PREFIX) {
            if let Some(peer) = spine::peer_for(session_id) {
                return Some(peer);
            }
        }
        #[cfg(test)]
        if let Some(conn) = self.test_connection.lock().clone() {
            return Some(conn);
        }
        if let Some(peer) = spine::peer_for(session_id) {
            return Some(peer);
        }
        spine::current_conn()
    }

    fn relist_projects(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(conn, "_goose/unstable/sources/list", json!({"type": "project"})) {
            if let Some(core) = self.owner_core() {
                core.note_project_catalog();
            }
            let projects = result.get("sources").cloned().unwrap_or(Value::Null);
            self.listener.on_projects(projects.to_string());
        }
    }

    fn relist_skills(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(conn, "_goose/unstable/sources/list", json!({"type": "skill"})) {
            let skills = result.get("sources").cloned().unwrap_or(Value::Null);
            self.listener.on_skills(skills.to_string());
        }
    }

    fn relist_sources(&self, conn: &dyn RpcConn, source_type: &str) {
        if source_type == "skill" {
            self.relist_skills(conn);
        } else {
            self.relist_projects(conn);
        }
    }

    fn relist_recipes(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(conn, "_goose/unstable/recipes/list", json!({})) {
            let recipes = result.get("recipes").cloned().unwrap_or(Value::Null);
            self.listener.on_recipes(recipes.to_string());
        }
    }

    fn relist_schedules(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(conn, "_goose/unstable/schedules/list", json!({})) {
            let schedules = result.get("jobs").cloned().unwrap_or(Value::Null);
            self.listener.on_schedules(schedules.to_string());
        }
    }

    fn relist_tools(&self, conn: &dyn RpcConn, session_id: &str) {
        if let Some(result) =
            self.call(conn, "_goose/unstable/tools/list", json!({"sessionId": session_id}))
        {
            let tools = result.get("tools").cloned().unwrap_or(Value::Null);
            self.listener.on_tools(session_id.to_string(), tools.to_string());
        }
    }

    fn relist_session_extensions(&self, conn: &dyn RpcConn, session_id: &str) {
        if let Some(result) = self.call(
            conn,
            "_goose/unstable/session/extensions/list",
            json!({"sessionId": session_id}),
        ) {
            let extensions = result.get("extensions").cloned().unwrap_or(Value::Null);
            self.listener.on_session_extensions(session_id.to_string(), extensions.to_string());
        }
    }

    fn relist_global_extensions(&self, conn: &dyn RpcConn) {
        if let Some(result) = self.call(conn, "_goose/unstable/config/extensions/list", json!({})) {
            let extensions = result.get("extensions").cloned().unwrap_or(Value::Null);
            self.listener.on_extensions(extensions.to_string());
        }
    }

    fn schedule_mutation(&self, op: &str, schedule_id: String) {
        let Some(conn) = self.main_conn() else { return };
        self.call(
            &*conn,
            &format!("_goose/unstable/schedules/{op}"),
            json!({"scheduleId": schedule_id}),
        );
        self.relist_schedules(&*conn);
    }
}

/// A config value as the UI's string-shaped `on_config_value` wants it. Goose
/// returns a JSON value (numbers and booleans are common: `GOOSE_MODE`,
/// `max_turns`), so only JSON null becomes an empty string.
fn config_value_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// Decode a `_goose/unstable/tools/call` reply ONCE for every consumer
/// (the shim's `tools_call_named`, `tasks.rs` and `Core`'s hidden-session calls).
///
/// Returns the concatenated text blocks, the error flag and the JSON object a
/// text block carries, when it carries one. Goose spells the flag `isError`;
/// `is_error` is accepted too so a shape change degrades into a reported error
/// rather than silent empty content. Non-text blocks are ignored, never
/// stringified. `payload` tries the concatenation first and falls back to the
/// first text block, so a multi-block reply whose first block was JSON still
/// parses exactly as the old attachment reader did.
pub(crate) fn parse_tool_call_reply(reply: &Value) -> (String, bool, Option<Value>) {
    let mut text = String::new();
    let mut first_text: Option<&str> = None;
    if let Some(blocks) = reply.get("content").and_then(Value::as_array) {
        for block in blocks {
            if let Some(t) = block.get("text").and_then(Value::as_str) {
                if first_text.is_none() {
                    first_text = Some(t);
                }
                text.push_str(t);
            }
        }
    }
    let is_error = reply
        .get("isError")
        .or_else(|| reply.get("is_error"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let payload = serde_json::from_str::<Value>(&text).ok().or_else(|| {
        first_text
            .filter(|first| *first != text.as_str())
            .and_then(|first| serde_json::from_str::<Value>(first).ok())
    });
    (text, is_error, payload)
}

/// The KEY goose files a session extension under, from the NAME the transcript
/// and the tools sheet show.
///
/// `remove_session_extension` matches `ExtensionConfig::key()`, which goose
/// derives with its own `name_to_key` (lowercase; alphanumerics, `_` and `-`
/// kept; whitespace dropped; anything else as `_`). A client that passes the
/// display name — "Attachments", "Extension Manager" — is answered
/// `Invalid params: Extension 'Attachments' not found`, and the toggle looks
/// broken even though the server is behaving. Normalising HERE keeps that rule
/// in one place instead of asking every UI to lowercase its labels.
pub(crate) fn extension_key_of(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            key.push(c.to_ascii_lowercase());
        } else if c.is_whitespace() {
            continue;
        } else {
            key.push('_');
        }
    }
    key
}

#[cfg(test)]
impl GrouseUnstable {
    fn set_test_connection(&self, conn: Arc<dyn RpcConn>) {
        *self.test_connection.lock() = Some(conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    /// Serializes tests that touch `spine::current_conn()` — a crate-global registry, so
    /// concurrent tests would race each other's stubs.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    // -----------------------------------------------------------------------
    // Stub Conn (the rpc seam) + recording listener
    // -----------------------------------------------------------------------

    /// A scripted `RpcConn`: replies are consumed FIFO; every call is recorded.
    #[derive(Debug)]
    struct StubConn {
        calls: Mutex<Vec<(String, Value)>>,
        script: Mutex<Vec<Result<Value, spine::AcpError>>>,
        session: Mutex<Option<String>>,
        ready: Mutex<bool>,
        tags: AtomicBool,
        working_dir_updates: Mutex<Vec<(String, String)>>,
    }

    impl StubConn {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                script: Mutex::new(Vec::new()),
                session: Mutex::new(None),
                ready: Mutex::new(true),
                tags: AtomicBool::new(false),
                working_dir_updates: Mutex::new(Vec::new()),
            })
        }

        fn script(&self, replies: Vec<Result<Value, spine::AcpError>>) {
            self.script.lock().extend(replies);
        }

        fn set_session(&self, session_id: &str) {
            *self.session.lock() = Some(session_id.to_string());
        }

        fn set_ready(&self, ready: bool) {
            *self.ready.lock() = ready;
        }

        fn set_tags(&self, supported: bool) {
            self.tags.store(supported, std::sync::atomic::Ordering::Relaxed);
        }

        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().clone()
        }
    }

    impl RpcConn for StubConn {
        fn supports_goose(&self) -> bool {
            true
        }

        fn supports_tags(&self) -> bool {
            self.tags.load(std::sync::atomic::Ordering::Relaxed)
        }

        fn is_ready(&self) -> bool {
            *self.ready.lock()
        }

        fn working_dir_updated(&self, session_id: &str, cwd: &str) {
            self.working_dir_updates
                .lock()
                .push((session_id.to_string(), cwd.to_string()));
        }

        fn rpc(&self, method: &str, params: Value) -> Result<Value, spine::AcpError> {
            self.calls.lock().push((method.to_string(), params));
            let mut script = self.script.lock();
            if script.is_empty() {
                return Ok(Value::Null);
            }
            script.remove(0)
        }

        fn active_session_id(&self) -> Option<String> {
            self.session.lock().clone()
        }
    }

    /// One recorded listener call, in (method, args) form.
    #[derive(Debug, Clone, PartialEq)]
    enum Ev {
        Export(String),
        RecipeParams(SessionOwner, String, String),
        Elicitation(SessionOwner, String, String, String),
        CompactionStatus(String),
        Usage(i64, i64, f64),
        MessageUsage(u64, u64, u64, f64),
        AppResource(String, String),
        Recipes(String),
        Schedules(String),
        Projects(String),
        Skills(String),
        Tools(String, String),
        Extensions(String),
        SessionExtensions(String, String),
        ExtensionCatalog(String, String),
        ConfigValue(String, String),
        SupportedModels(String, String),
        Providers(String),
        PeerProviders(String, String),
        SessionProbe(String, String, i64),
        ContextReport(String, String),
        ToolResult(String, bool),
        DictationConfig(String),
        Transcript(String),
        Error(String, String),
    }

    #[derive(Default)]
    struct RecordingListener {
        events: Mutex<Vec<Ev>>,
    }

    impl RecordingListener {
        fn events(&self) -> Vec<Ev> {
            self.events.lock().clone()
        }
    }

    impl GrouseUnstableListener for Arc<RecordingListener> {
        fn on_export(&self, data: String) {
            self.events.lock().push(Ev::Export(data));
        }
        fn on_recipe_params(&self, owner: SessionOwner, request_id: String, parameters: String) {
            self.events.lock().push(Ev::RecipeParams(owner, request_id, parameters));
        }
        fn on_elicitation(&self, owner: SessionOwner, request_id: String, schema: String, session_id: String) {
            self.events.lock().push(Ev::Elicitation(owner, request_id, schema, session_id));
        }
        fn on_compaction_status(&self, message: String) {
            self.events.lock().push(Ev::CompactionStatus(message));
        }
        fn on_usage(&self, used: i64, size: i64, cost: f64) {
            self.events.lock().push(Ev::Usage(used, size, cost));
        }
        fn on_message_usage(&self, output_tokens: u64, elapsed_ms: u64, ttft: u64, cost: f64) {
            self.events
                .lock()
                .push(Ev::MessageUsage(output_tokens, elapsed_ms, ttft, cost));
        }
        fn on_app_resource(&self, key: String, html: String) {
            self.events.lock().push(Ev::AppResource(key, html));
        }
        fn on_recipes(&self, recipes: String) {
            self.events.lock().push(Ev::Recipes(recipes));
        }
        fn on_schedules(&self, schedules: String) {
            self.events.lock().push(Ev::Schedules(schedules));
        }
        fn on_projects(&self, projects: String) {
            self.events.lock().push(Ev::Projects(projects));
        }
        fn on_skills(&self, skills: String) {
            self.events.lock().push(Ev::Skills(skills));
        }
        fn on_tools(&self, session_id: String, tools: String) {
            self.events.lock().push(Ev::Tools(session_id, tools));
        }
        fn on_extensions(&self, extensions: String) {
            self.events.lock().push(Ev::Extensions(extensions));
        }
        fn on_session_extensions(&self, session_id: String, extensions: String) {
            self.events
                .lock()
                .push(Ev::SessionExtensions(session_id, extensions));
        }
        fn on_extension_catalog(&self, session_id: String, extensions: String) {
            self.events
                .lock()
                .push(Ev::ExtensionCatalog(session_id, extensions));
        }
        fn on_config_value(&self, key: String, value: String) {
            self.events.lock().push(Ev::ConfigValue(key, value));
        }
        fn on_supported_models(&self, provider: String, models: String) {
            self.events
                .lock()
                .push(Ev::SupportedModels(provider, models));
        }
        fn on_providers(&self, providers: String) {
            self.events.lock().push(Ev::Providers(providers));
        }
        fn on_peer_providers(&self, peer: String, providers: String) {
            self.events.lock().push(Ev::PeerProviders(peer, providers));
        }
        fn on_context_report(&self, session_id: String, report: String) {
            self.events.lock().push(Ev::ContextReport(session_id, report));
        }
        fn on_session_probe(&self, session_id: String, updated_at: String, message_count: i64) {
            self.events
                .lock()
                .push(Ev::SessionProbe(session_id, updated_at, message_count));
        }
        fn on_tool_result(&self, text: String, is_error: bool) {
            self.events.lock().push(Ev::ToolResult(text, is_error));
        }
        fn on_dictation_config(&self, providers: String) {
            self.events.lock().push(Ev::DictationConfig(providers));
        }
        fn on_transcript(&self, text: String) {
            self.events.lock().push(Ev::Transcript(text));
        }
        fn on_error(&self, method: String, message: String) {
            self.events.lock().push(Ev::Error(method, message));
        }
    }

    /// Install a stub conn in the registry and build a GrouseUnstable over a recording
    /// listener; returns (unstable, listener).
    fn harness(stub: Arc<StubConn>) -> (Arc<GrouseUnstable>, Arc<RecordingListener>) {
        spine::set_current_conn(Some(stub.clone()));
        let rec = Arc::new(RecordingListener::default());
        let unstable = GrouseUnstable::new(Box::new(rec.clone()));
        unstable.set_test_connection(stub);
        (unstable, rec)
    }

    fn err() -> spine::AcpError {
        spine::AcpError::new(-32602, "boom")
    }

    /// Assert the recorded call sequence matches (method, params) pairs.
    fn assert_calls(stub: &StubConn, expected: &[(&str, Value)]) {
        let calls: Vec<(String, Value)> = stub.calls();
        let expected: Vec<(String, Value)> = expected
            .iter()
            .map(|(m, p)| (m.to_string(), p.clone()))
            .collect();
        assert_eq!(calls, expected);
    }

    // -----------------------------------------------------------------------
    // Reply / re-list patterns
    // -----------------------------------------------------------------------

    #[test]
    fn public_unstable_calls_wait_for_the_ready_handshake() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_ready(false);
        let (g, _rec) = harness(stub.clone());

        g.recipes_list();
        g.providers_refresh();
        assert!(
            stub.calls().is_empty(),
            "a connecting connection must not receive _goose RPCs, including provider refresh"
        );

        stub.set_ready(true);
        stub.script(vec![
            Ok(json!({"recipes": []})),
            Ok(Value::Null),
            Ok(json!({"entries": []})),
        ]);
        g.recipes_list();
        g.providers_refresh();
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/recipes/list", json!({})),
                (
                    "_goose/unstable/providers/inventory/refresh",
                    json!({"providerIds": []}),
                ),
                ("_goose/unstable/providers/list", json!({"providerIds": []})),
            ],
        );
    }

    #[test]
    fn working_dir_update_notifies_only_after_success() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(Value::Null), Err(err())]);
        let (g, _rec) = harness(stub.clone());
        g.working_dir_update("s1".to_string(), "/new".to_string());
        assert_eq!(
            *stub.working_dir_updates.lock(),
            vec![("s1".to_string(), "/new".to_string())]
        );
        g.working_dir_update("s1".to_string(), "/bad".to_string());
        assert_eq!(
            stub.working_dir_updates.lock().len(),
            1,
            "a failed rewrite must not invalidate or change cwd metadata"
        );
    }

    #[test]
    fn working_dir_update_is_scoped_to_the_originating_core() {
        struct OwnerConn {
            core: Arc<crate::Core>,
        }
        impl RpcConn for OwnerConn {
            fn supports_goose(&self) -> bool {
                true
            }

            fn is_ready(&self) -> bool {
                true
            }

            fn rpc(&self, _method: &str, _params: Value) -> Result<Value, spine::AcpError> {
                Ok(Value::Null)
            }

            fn active_session_id(&self) -> Option<String> {
                None
            }

            fn working_dir_updated(&self, session_id: &str, cwd: &str) {
                self.core.on_working_dir_updated(session_id, cwd);
            }
        }

        let make_core = |name: &str| {
            let dir = std::env::temp_dir().join(format!(
                "grouse-owner-{name}-{}",
                std::process::id()
            ));
            crate::Core::new(
                Box::new(crate::session::hub::NullListener),
                dir.to_string_lossy().to_string(),
            )
        };
        let core_a = make_core("a");
        let core_b = make_core("b");
        for (core, cwd, wire) in [(&core_a, "/old-a", "hidden-a"), (&core_b, "/old-b", "hidden-b")] {
            core.inner
                .state
                .lock()
                .session_cwds
                .insert("shared".to_string(), cwd.to_string());
            core.inner.file_sessions.lock().insert(
                "main:shared".to_string(),
                (wire.to_string(), cwd.to_string()),
            );
        }
        let unstable = GrouseUnstable::new(Box::new(Arc::new(RecordingListener::default())));

        let conn_a = Arc::new(OwnerConn {
            core: core_a.clone(),
        });
        spine::set_current_conn(Some(conn_a.clone()));
        unstable.working_dir_update("shared".to_string(), "/new-a".to_string());
        assert_eq!(
            core_a.inner.state.lock().session_cwds.get("shared").map(String::as_str),
            Some("/new-a")
        );
        assert!(core_a.inner.file_sessions.lock().is_empty());
        assert_eq!(
            core_b.inner.state.lock().session_cwds.get("shared").map(String::as_str),
            Some("/old-b")
        );
        assert_eq!(core_b.inner.file_sessions.lock().len(), 1);

        let conn_b = Arc::new(OwnerConn {
            core: core_b.clone(),
        });
        spine::set_current_conn(Some(conn_b.clone()));
        unstable.working_dir_update("shared".to_string(), "/new-b".to_string());
        assert_eq!(
            core_b.inner.state.lock().session_cwds.get("shared").map(String::as_str),
            Some("/new-b")
        );
        assert!(core_b.inner.file_sessions.lock().is_empty());
        assert_eq!(
            core_a.inner.state.lock().session_cwds.get("shared").map(String::as_str),
            Some("/new-a")
        );
        spine::set_current_conn(None);
    }

    #[test]
    fn owner_route_does_not_follow_another_cores_current_connection() {
        fn attach_conn(core: &Arc<crate::Core>) -> Arc<crate::spine::Conn> {
            let config = crate::ServerConfig {
                host: "127.0.0.1".to_string(),
                port: 1,
                secret_key: String::new(),
                use_tls: false,
                accept_invalid_certs: false,
                ca_cert_pem: None,
                cwd: "/tmp".to_string(),
                auto_connect: false,
                client_id: "owner-route-test".to_string(),
                initial_recipe_id: None,
                initial_project_id: None,
            };
            let (conn, _ready) = crate::spine::Conn::new(
                core.inner.listener.clone(),
                core.inner.hub.clone(),
                core.host(),
                config,
                crate::spine::ConnectSpec::Attach,
            );
            *core.inner.conn.lock() = Some(conn.clone());
            conn
        }
        fn make_core(name: &str) -> Arc<crate::Core> {
            let dir = std::env::temp_dir().join(format!(
                "grouse-owner-route-{name}-{}",
                std::process::id()
            ));
            crate::Core::new(
                Box::new(crate::session::hub::NullListener),
                dir.to_string_lossy().to_string(),
            )
        }

        let core_a = make_core("a");
        let core_b = make_core("b");
        let conn_a = attach_conn(&core_a);
        let conn_b = attach_conn(&core_b);
        let unstable_a = GrouseUnstable::new(Box::new(Arc::new(RecordingListener::default())));
        let unstable_b = GrouseUnstable::new(Box::new(Arc::new(RecordingListener::default())));
        unstable_a.set_owner(core_a.clone());
        unstable_b.set_owner(core_b.clone());

        // Core B is the process-global current connection. Core A's bound shim
        // must still route to Core A, and Core B's shim to Core B.
        spine::set_current_conn(Some(conn_b.clone()));
        let routed_a = unstable_a.route("shared").expect("Core A route");
        let routed_b = unstable_b.route("shared").expect("Core B route");
        let expected_a: Arc<dyn RpcConn> = conn_a.clone();
        let expected_b: Arc<dyn RpcConn> = conn_b.clone();
        assert!(Arc::ptr_eq(&routed_a, &expected_a));
        assert!(Arc::ptr_eq(&routed_b, &expected_b));
        let global_a = unstable_a.main_conn().expect("Core A global route");
        let global_b = unstable_b.main_conn().expect("Core B global route");
        assert!(Arc::ptr_eq(&global_a, &expected_a));
        assert!(Arc::ptr_eq(&global_b, &expected_b));

        core_a.inner.hub.display("shared-a");
        core_b.inner.hub.display("shared-b");
        spine::register_displayed_resolver(Arc::new(|| Some("shared-b".to_string())));
        let control_a = unstable_a.control_conn().expect("Core A control route");
        let control_b = unstable_b.control_conn().expect("Core B control route");
        assert!(Arc::ptr_eq(&control_a, &expected_a));
        assert!(Arc::ptr_eq(&control_b, &expected_b));
        spine::register_displayed_resolver(Arc::new(|| None));
        spine::set_current_conn(None);
    }

    #[test]
    fn inbound_notifications_are_filtered_by_source_owner() {
        fn make_core(name: &str) -> Arc<crate::Core> {
            let dir = std::env::temp_dir().join(format!(
                "grouse-listener-owner-{name}-{}",
                std::process::id()
            ));
            crate::Core::new(
                Box::new(crate::session::hub::NullListener),
                dir.to_string_lossy().to_string(),
            )
        }
        let core_a = make_core("a");
        let core_b = make_core("b");
        let rec_a = Arc::new(RecordingListener::default());
        let rec_b = Arc::new(RecordingListener::default());
        let unstable_a = GrouseUnstable::new(Box::new(rec_a.clone()));
        let unstable_b = GrouseUnstable::new(Box::new(rec_b.clone()));
        unstable_a.set_owner(core_a.clone());
        unstable_b.set_owner(core_b.clone());
        let params = json!({"update": {"sessionUpdate": "status_message", "status": {"message": "hello"}}});

        spine::dispatch_custom_notification(
            "_goose/unstable/session/update",
            params.clone(),
            Arc::as_ptr(&core_a) as usize,
        );
        assert_eq!(rec_a.events().len(), 1);
        assert!(rec_b.events().is_empty());

        spine::dispatch_custom_notification(
            "_goose/unstable/session/update",
            params,
            Arc::as_ptr(&core_b) as usize,
        );
        assert_eq!(rec_a.events().len(), 1);
        assert_eq!(rec_b.events().len(), 1);
    }

    #[test]
    fn recipes_list_emits_payload() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({
            "recipes": [{"id": "r1", "recipe": {"title": "T"}, "schedule_cron": null}]
        }))]);
        let (g, rec) = harness(stub.clone());

        g.recipes_list();

        match rec.events().as_slice() {
            [Ev::Recipes(payload)] => {
                let parsed: Value = serde_json::from_str(payload).unwrap();
                assert_eq!(parsed, json!([{"id": "r1", "recipe": {"title": "T"}, "schedule_cron": null}]));
            }
            other => panic!("expected one on_recipes, got {other:?}"),
        }
        assert_calls(&stub, &[("_goose/unstable/recipes/list", json!({}))]);
    }

    #[test]
    fn dictation_transcribe_emits_text() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({"text": "hello world"}))]);
        let (g, rec) = harness(stub.clone());

        g.dictation_transcribe("QUJD".to_string(), "audio/wav".to_string(), "openai".to_string());

        assert_eq!(rec.events(), vec![Ev::Transcript("hello world".to_string())]);
        assert_calls(
            &stub,
            &[(
                "_goose/unstable/dictation/transcribe",
                json!({"audio": "QUJD", "mimeType": "audio/wav", "provider": "openai"}),
            )],
        );
    }

    #[test]
    fn dictation_config_emits_providers() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({"providers": {"openai": {"configured": true}}}))]);
        let (g, rec) = harness(stub.clone());

        g.dictation_config();

        match rec.events().as_slice() {
            [Ev::DictationConfig(payload)] => {
                let parsed: Value = serde_json::from_str(payload).unwrap();
                assert_eq!(parsed, json!({"openai": {"configured": true}}));
            }
            other => panic!("expected one on_dictation_config, got {other:?}"),
        }
        assert_calls(&stub, &[("_goose/unstable/dictation/config", json!({}))]);
    }

    #[test]
    fn providers_list_stamps_has_credentials() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"entries": [
                {"providerId": "anthropic", "configured": true},
                {"providerId": "lmstudio", "configured": true},
                {"providerId": "aimlapi", "configured": false}
            ]})),
            Ok(json!({"fields": [{"key": "ANTHROPIC_API_KEY", "isSet": true}]})),
            Ok(json!({"fields": [{"key": "LMSTUDIO_HOST", "isSet": false}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.providers_list();

        match rec.events().as_slice() {
            [Ev::Providers(payload)] => {
                let parsed: Value = serde_json::from_str(payload).unwrap();
                let entries = parsed.as_array().unwrap();
                assert_eq!(entries[0]["hasCredentials"], json!(true), "anthropic has a key set");
                assert_eq!(entries[1]["hasCredentials"], json!(false), "lmstudio has nothing set");
                assert_eq!(entries[2]["hasCredentials"], json!(false), "unconfigured is not probed");
            }
            other => panic!("expected one on_providers, got {other:?}"),
        }
        // Only the `configured` entries are probed, in order.
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/providers/list", json!({"providerIds": []})),
                ("_goose/unstable/providers/config/read", json!({"providerId": "anthropic"})),
                ("_goose/unstable/providers/config/read", json!({"providerId": "lmstudio"})),
            ],
        );
    }

    #[test]
    fn providers_list_failed_read_keeps_configured() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"entries": [{"providerId": "openai", "configured": true}]})),
            Err(err()), // a server without providers/config/read
        ]);
        let (g, rec) = harness(stub.clone());

        g.providers_list();

        match rec.events().as_slice() {
            [Ev::Providers(payload)] => {
                let parsed: Value = serde_json::from_str(payload).unwrap();
                assert_eq!(parsed[0]["hasCredentials"], json!(true), "unknown must not hide the provider");
            }
            other => panic!("expected one on_providers, got {other:?}"),
        }
    }

    #[test]
    fn providers_refresh_refreshes_from_the_provider_apis_before_listing() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"refreshed": ["openai"], "skipped": []})),
            Ok(json!({"entries": [{
                "providerId": "openai", "configured": false,
                "models": [{"id": "new-model", "name": "New Model"}]
            }]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.providers_refresh();

        match rec.events().as_slice() {
            [Ev::Providers(payload)] => {
                assert!(payload.contains("new-model"), "the refreshed inventory is read: {payload}");
            }
            other => panic!("expected one on_providers, got {other:?}"),
        }
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/providers/inventory/refresh", json!({"providerIds": []})),
                ("_goose/unstable/providers/list", json!({"providerIds": []})),
            ],
        );
    }

    #[test]
    fn providers_refresh_still_lists_when_refresh_is_unavailable() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Err(err()), // a server without providers/inventory/refresh
            Ok(json!({"entries": [{"providerId": "openai", "configured": false}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.providers_refresh();

        match rec.events().as_slice() {
            [Ev::Providers(payload)] => {
                assert!(payload.contains("openai"), "the cached inventory still paints: {payload}");
            }
            other => panic!("expected only the list event, got {other:?}"),
        }
    }

    #[test]
    fn providers_refresh_for_refreshes_the_peer_and_answers_on_its_own_event() {
        let _guard = TEST_LOCK.lock();
        let main = StubConn::new();
        let peer = StubConn::new();
        peer.script(vec![
            Ok(json!({"refreshed": ["localai"], "skipped": []})),
            Ok(json!({"entries": [{
                "providerId": "localai", "configured": false,
                "models": [{"id": "peer-model", "name": "Peer Model"}]
            }]})),
        ]);
        let peer_conn: Arc<dyn RpcConn> = peer.clone();
        spine::register_peer_label_resolver(Arc::new(move |label: &str| {
            (label == "desk").then(|| peer_conn.clone())
        }));
        let (g, rec) = harness(main.clone());

        g.providers_refresh_for("desk".to_string());

        match rec.events().as_slice() {
            [Ev::PeerProviders(label, payload)] => {
                assert_eq!(label, "desk");
                assert!(payload.contains("peer-model"), "the refreshed peer inventory travels: {payload}");
            }
            other => panic!("expected one on_peer_providers, got {other:?}"),
        }
        assert_calls(
            &peer,
            &[
                ("_goose/unstable/providers/inventory/refresh", json!({"providerIds": []})),
                ("_goose/unstable/providers/list", json!({"providerIds": []})),
            ],
        );
        assert!(main.calls().is_empty(), "Main's inventory must not be touched: {:?}", main.calls());

        spine::register_peer_label_resolver(
            Arc::new(|_: &str| -> Option<Arc<dyn RpcConn>> { None }),
        );
    }

    #[test]
    fn recipes_delete_relists() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // delete reply
            Ok(json!({"recipes": []})), // re-list reply
        ]);
        let (g, rec) = harness(stub.clone());

        g.recipes_delete("r1".to_string());

        assert_eq!(
            rec.events(),
            vec![Ev::Recipes("[]".to_string())],
            "the mutation reply carries no body; the re-list is what the UI sees"
        );
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/recipes/delete", json!({"id": "r1"})),
                ("_goose/unstable/recipes/list", json!({})),
            ],
        );
    }

    #[test]
    fn recipes_schedule_relists_schedules_and_recipes_with_explicit_null() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // schedule reply
            Ok(json!({"jobs": [{"id": "j1", "cron": "0 9 * * *"}]})),
            Ok(json!({"recipes": [{"id": "r1"}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.recipes_schedule("r1".to_string(), None);

        assert_eq!(rec.events(), vec![Ev::Schedules("[{\"id\":\"j1\",\"cron\":\"0 9 * * *\"}]".to_string()), Ev::Recipes("[{\"id\":\"r1\"}]".to_string())]);
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/recipes/schedule", json!({"id": "r1", "cron_schedule": null})),
                ("_goose/unstable/schedules/list", json!({})),
                ("_goose/unstable/recipes/list", json!({})),
            ],
        );
    }

    #[test]
    fn sources_list_dispatches_project_vs_skill() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({
            "sources": [{"name": "Project", "path": "projects/p.md", "description": "d"}]
        }))]);
        let (g, rec) = harness(stub.clone());

        g.sources_list("project".to_string());
        assert_eq!(
            rec.events(),
            vec![Ev::Projects("[{\"name\":\"Project\",\"path\":\"projects/p.md\",\"description\":\"d\"}]".to_string())],
            "sources/list type=project must surface as on_projects"
        );

        stub.script(vec![Ok(json!({
            "sources": [{"name": "Skill", "path": "skills/s.md", "writable": true}]
        }))]);
        g.sources_list("skill".to_string());
        assert_eq!(
            rec.events().last(),
            Some(&Ev::Skills("[{\"name\":\"Skill\",\"path\":\"skills/s.md\",\"writable\":true}]".to_string())),
            "sources/list type=skill must surface as on_skills"
        );

        // Both list calls share one wire method; only the type param differs.
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/sources/list", json!({"type": "project"})),
                ("_goose/unstable/sources/list", json!({"type": "skill"})),
            ],
        );
    }

    /// Projects are the MAIN server's groups, not the peer chat's. Asking the displayed
    /// session's wire made the drawer paint a roam peer's project list (usually empty), so
    /// the user's own projects vanished from every chat opened on a peer (gh #43). The same
    /// redirect was what made Skills/Recipes answer with the wrong server's error (gh #50).
    #[test]
    fn sources_list_asks_the_main_conn_not_the_displayed_peer() {
        let _guard = TEST_LOCK.lock();
        let main = StubConn::new();
        main.script(vec![Ok(json!({
            "sources": [{"name": "MainProject", "path": "projects/main.md"}]
        }))]);
        let peer = StubConn::new();
        let peer_conn: Arc<dyn RpcConn> = peer.clone();
        spine::register_peer_resolver(Arc::new(move |_id: &str| Some(peer_conn.clone())));
        spine::register_displayed_resolver(Arc::new(|| Some("roam:peer:abc".to_string())));
        let (g, rec) = harness(main.clone());

        g.sources_list("project".to_string());

        assert_eq!(
            rec.events(),
            vec![Ev::Projects(
                "[{\"name\":\"MainProject\",\"path\":\"projects/main.md\"}]".to_string()
            )],
            "the list must still surface, or the drawer is empty for the wrong reason"
        );
        assert_calls(
            &main,
            &[("_goose/unstable/sources/list", json!({"type": "project"}))],
        );
        assert!(
            peer.calls().is_empty(),
            "the displayed roam peer must not answer a server-global catalog: {:?}",
            peer.calls()
        );

        // Restore the neutral resolvers so other tests are unaffected.
        spine::register_peer_resolver(Arc::new(|_: &str| -> Option<Arc<dyn RpcConn>> { None }));
        spine::register_displayed_resolver(Arc::new(|| None::<String>));
    }

    /// An endpoint-scoped provider inventory answers the PEER (and on its own event), so the
    /// advisor picker on an endpoint page lists that box's models — grouse#49/#63. It must
    /// not touch the main inventory the shared screens read.
    #[test]
    fn an_endpoint_scoped_provider_list_answers_on_the_peer_event() {
        let _guard = TEST_LOCK.lock();
        let main = StubConn::new();
        let peer = StubConn::new();
        peer.script(vec![
            Ok(json!({"entries": [{
                "providerId": "localai", "providerName": "LocalAI", "configured": true,
                "models": [{"id": "qwen4-35b", "name": "Qwen4 35B"}]
            }]})),
            // `stamp_has_credentials` probes the configured provider once.
            Ok(json!({"fields": [{"key": "HOST", "isSet": true}]})),
        ]);
        let peer_conn: Arc<dyn RpcConn> = peer.clone();
        spine::register_peer_label_resolver(Arc::new(move |label: &str| {
            (label == "desk").then(|| peer_conn.clone())
        }));
        let (g, rec) = harness(main.clone());

        g.providers_list_for("desk".to_string());

        let events = rec.events();
        let (peer_label, payload) = match events.as_slice() {
            [Ev::PeerProviders(peer, payload)] => (peer.clone(), payload.clone()),
            other => panic!("expected one peer_providers event, got {other:?}"),
        };
        assert_eq!(peer_label, "desk");
        assert!(payload.contains("qwen4-35b"), "the peer's models travel: {payload}");
        assert!(payload.contains("\"hasCredentials\":true"));
        assert!(
            main.calls().is_empty(),
            "Main's inventory must not be touched: {:?}",
            main.calls()
        );

        // An endpoint that is not connected answers an error and calls nobody.
        let before = peer.calls().len();
        g.providers_list_for("ghost".to_string());
        assert_eq!(peer.calls().len(), before);
        assert!(
            matches!(rec.events().last(), Some(Ev::Error(m, _)) if m.contains("ghost")),
            "{:?}",
            rec.events()
        );

        spine::register_peer_label_resolver(
            Arc::new(|_: &str| -> Option<Arc<dyn RpcConn>> { None }),
        );
    }

    /// An endpoint-addressed config call goes to THAT endpoint, never Main, and an unknown
    /// label is an error rather than a silent write to the wrong server (gh #49: the
    /// per-endpoint advisor model lives in that server's config).
    #[test]
    fn endpoint_addressed_config_reaches_that_peer_and_never_main() {
        let _guard = TEST_LOCK.lock();
        let main = StubConn::new();
        main.script(vec![Ok(json!({"value": "main-model"}))]);
        let peer = StubConn::new();
        peer.script(vec![
            Ok(json!({"value": "peer-model"})),
            Ok(json!({})),
        ]);
        let peer_conn: Arc<dyn RpcConn> = peer.clone();
        spine::register_peer_label_resolver(Arc::new(move |label: &str| {
            (label == "desk").then(|| peer_conn.clone())
        }));
        let (g, rec) = harness(main.clone());

        g.config_read_for("desk".to_string(), crate::ADVISOR_MODEL_KEY.to_string(), false);
        assert_eq!(
            rec.events(),
            vec![Ev::ConfigValue(
                format!("config:{}", crate::ADVISOR_MODEL_KEY),
                "peer-model".to_string()
            )],
            "the read must surface the PEER's value"
        );
        assert_calls(
            &peer,
            &[(
                "_goose/unstable/config/read",
                json!({"key": crate::ADVISOR_MODEL_KEY, "isSecret": false}),
            )],
        );
        assert!(
            main.calls().is_empty(),
            "main must not answer an endpoint-addressed read: {:?}",
            main.calls()
        );

        g.config_upsert_for(
            "desk".to_string(),
            crate::ADVISOR_MODEL_KEY.to_string(),
            "qwen4".to_string(),
            false,
        );
        assert_eq!(
            peer.calls().last().cloned(),
            Some((
                "_goose/unstable/config/upsert".to_string(),
                json!({"key": crate::ADVISOR_MODEL_KEY, "value": "qwen4", "isSecret": false}),
            )),
            "the write lands on the peer"
        );

        // An endpoint that is not connected writes NOTHING and says so; it must never
        // fall back to Main, which would put the setting on the wrong server.
        let peer_before = peer.calls().len();
        g.config_remove_for("ghost".to_string(), crate::ADVISOR_MODEL_KEY.to_string(), false);
        assert_eq!(peer.calls().len(), peer_before, "no call to a live peer");
        assert!(main.calls().is_empty(), "no fallback to Main: {:?}", main.calls());
        assert!(
            matches!(rec.events().last(), Some(Ev::Error(m, _)) if m.contains("ghost")),
            "an unknown endpoint must surface an error: {:?}",
            rec.events()
        );

        spine::register_peer_label_resolver(
            Arc::new(|_: &str| -> Option<Arc<dyn RpcConn>> { None }),
        );
    }

    #[test]
    fn sources_create_project_relists_projects_with_global_target() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // create reply
            Ok(json!({"sources": [{"name": "New", "path": "projects/new.md"}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.sources_create("project".to_string(), "New".to_string(), "desc".to_string(), String::new());

        assert_eq!(
            rec.events(),
            vec![Ev::Projects("[{\"name\":\"New\",\"path\":\"projects/new.md\"}]".to_string())]
        );
        assert_calls(
            &stub,
            &[
                (
                    "_goose/unstable/sources/create",
                    json!({"type": "project", "name": "New", "description": "desc", "content": "", "target": {"scope": "global"}}),
                ),
                ("_goose/unstable/sources/list", json!({"type": "project"})),
            ],
        );
    }

    #[test]
    fn sources_delete_skill_relists_skills() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // delete reply
            Ok(json!({"sources": []})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.sources_delete("skill".to_string(), "skills/old.md".to_string());

        assert_eq!(rec.events(), vec![Ev::Skills("[]".to_string())]);
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/sources/delete", json!({"type": "skill", "path": "skills/old.md"})),
                ("_goose/unstable/sources/list", json!({"type": "skill"})),
            ],
        );
    }

    #[test]
    fn session_project_refuses_unproven_tags_without_legacy_fallback() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        let (g, rec) = harness(stub.clone());

        g.session_project("s1".to_string(), None);

        assert!(stub.calls().is_empty(), "no legacy project mutation is allowed");
        assert!(matches!(
            rec.events().last(),
            Some(Ev::Error(method, message))
                if method == "_goose/unstable/session/project/update"
                    && message.contains("proven Grouse tags")
        ));
    }

    #[test]
    fn session_project_uses_grouse_tools_tags_when_supported() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_tags(true);
        stub.script(vec![
            Ok(json!({"sessionId": "hidden"})),
            Ok(Value::Null),
            Ok(json!({"content": [{"type": "text", "text": "{}"}]})),
            Ok(json!({"sources": []})),
        ]);
        let (g, _rec) = harness(stub.clone());
        g.set_projects_enabled(true);

        g.session_project("s1".to_string(), Some("alpha".to_string()));

        let calls = stub.calls();
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert_eq!(calls[0].0, "session/new");
        assert_eq!(calls[1].0, "session/set_mode");
        assert_eq!(calls[2].0, "_goose/unstable/tools/call");
        let params = &calls[2].1;
        assert_eq!(params["sessionId"], "hidden");
        assert_eq!(params["extensionName"], "grouse-tools");
        assert_eq!(params["name"], "grouse-tools__session_tag_set");
        assert_eq!(
            params["arguments"],
            json!({"sessionId": "s1", "key": "grouse.project", "value": "alpha"})
        );
        assert_eq!(calls[3].0, "_goose/unstable/sources/list");
        assert!(!calls.iter().any(|(method, _)| {
            method == "_goose/unstable/session/project/update"
        }));
    }

    #[test]
    fn context_report_emits_the_servers_attribution_verbatim() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        let report = json!({
            "model": {"provider": "gauvin-id", "modelName": "deepseek-v4.1-flash", "contextLimit": 1000000},
            "totalTokens": 3925,
            "segments": [
                {"category": "system_prompt", "label": "System prompt", "tokenCount": 796},
                {"category": "tool_definitions", "label": "tools", "tokenCount": 774,
                 "parts": [{"label": "nextcloud", "tokenCount": 400}]}
            ],
            "providerManagesContext": false,
            "autoCompactionPending": true
        });
        stub.script(vec![Ok(report.clone())]);
        let (g, rec) = harness(stub.clone());

        g.context_report("s1".to_string());

        assert_eq!(
            rec.events(),
            vec![Ev::ContextReport("s1".to_string(), report.to_string())]
        );
        assert_calls(
            &stub,
            &[("_goose/unstable/context/report", json!({"sessionId": "s1"}))],
        );
    }

    /// A server older than goose 1.58 does not have the method. That is a missing
    /// CAPABILITY, not a fault: the tap must stay quiet, or every donut press on an
    /// older server raised an error dialog about a feature the user never had.
    #[test]
    fn a_server_without_the_context_report_is_silent() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Err(err())]);
        let (g, rec) = harness(stub.clone());

        g.context_report("s1".to_string());

        assert!(rec.events().is_empty(), "got {:?}", rec.events());
    }

    #[test]
    fn config_read_emits_value_and_upsert_is_silent() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            // Goose's ConfigReadResponse has only `value`; any `key` it did
            // carry is not authoritative for the UI's outstanding request.
            Ok(json!({"key": "some-other-key", "value": "claude-3-7-sonnet"})),
            Ok(Value::Null), // upsert reply
        ]);
        let (g, rec) = harness(stub.clone());

        g.config_read("model".to_string());
        g.config_upsert("mode".to_string(), "auto".to_string());

        assert_eq!(rec.events(), vec![Ev::ConfigValue("model".to_string(), "claude-3-7-sonnet".to_string())]);
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/config/read", json!({"key": "model", "isSecret": false})),
                ("_goose/unstable/config/upsert", json!({"key": "mode", "value": "auto", "isSecret": false})),
            ],
        );
    }

    #[test]
    fn config_read_stringifies_non_string_values() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"value": 42})),
            Ok(json!({"value": true})),
            Ok(json!({"value": null})),
        ]);
        let (g, rec) = harness(stub.clone());

        for key in ["max_turns", "verbose", "unset"] {
            g.config_read(key.to_string());
        }

        assert_eq!(
            rec.events(),
            vec![
                Ev::ConfigValue("max_turns".to_string(), "42".to_string()),
                Ev::ConfigValue("verbose".to_string(), "true".to_string()),
                Ev::ConfigValue("unset".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn config_read_all_emits_only_server_entries_in_key_order() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({"config": {
            "max_turns": 200,
            "GOOSE_MODE": "auto",
            "verbose": true,
            "unset": null,
        }}))]);
        let (g, rec) = harness(stub.clone());

        g.config_read_all();

        assert_eq!(rec.events(), vec![
            Ev::ConfigValue("GOOSE_MODE".to_string(), "auto".to_string()),
            Ev::ConfigValue("max_turns".to_string(), "200".to_string()),
            Ev::ConfigValue("unset".to_string(), String::new()),
            Ev::ConfigValue("verbose".to_string(), "true".to_string()),
        ]);
        assert_calls(&stub, &[("_goose/unstable/config/read-all", json!({}))]);
    }

    #[test]
    fn config_read_all_without_an_object_config_emits_nothing() {
        let _guard = TEST_LOCK.lock();
        for reply in [json!({}), json!({"config": null}), json!({"config": []})] {
            let stub = StubConn::new();
            stub.script(vec![Ok(reply.clone())]);
            let (g, rec) = harness(stub.clone());

            g.config_read_all();

            assert!(rec.events().is_empty(), "reply {reply}: {:?}", rec.events());
            assert_calls(&stub, &[("_goose/unstable/config/read-all", json!({}))]);
        }
    }

    #[test]
    fn config_ex_methods_send_is_secret_and_remove_is_silent() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"value": "masked-token"})),
            Ok(json!({"value": "plain"})),
            Ok(Value::Null), // upsert reply
            Ok(Value::Null), // remove reply
        ]);
        let (g, rec) = harness(stub.clone());

        g.config_read_ex("token".to_string(), true);
        g.config_read_ex("token".to_string(), false);
        g.config_upsert_ex("token".to_string(), "new-token".to_string(), true);
        g.config_remove("token".to_string(), true);

        assert_eq!(rec.events(), vec![
            Ev::ConfigValue("secret:token".to_string(), "masked-token".to_string()),
            Ev::ConfigValue("config:token".to_string(), "plain".to_string()),
        ]);
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/config/read", json!({"key": "token", "isSecret": true})),
                ("_goose/unstable/config/read", json!({"key": "token", "isSecret": false})),
                ("_goose/unstable/config/upsert", json!({"key": "token", "value": "new-token", "isSecret": true})),
                ("_goose/unstable/config/remove", json!({"key": "token", "isSecret": true})),
            ],
        );
    }

    #[test]
    fn schedules_pause_and_run_now_relist_schedules() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // pause reply
            Ok(json!({"jobs": [{"id": "j1", "paused": true}]})),
            Ok(Value::Null), // run-now reply
            Ok(json!({"jobs": []})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.schedules_pause("j1".to_string());
        g.schedules_run_now("j1".to_string());

        assert_eq!(
            rec.events(),
            vec![
                Ev::Schedules("[{\"id\":\"j1\",\"paused\":true}]".to_string()),
                Ev::Schedules("[]".to_string()),
            ]
        );
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/schedules/pause", json!({"scheduleId": "j1"})),
                ("_goose/unstable/schedules/list", json!({})),
                ("_goose/unstable/schedules/run-now", json!({"scheduleId": "j1"})),
                ("_goose/unstable/schedules/list", json!({})),
            ],
        );
    }

    #[test]
    fn set_extension_enabled_and_add_relist_global_extensions() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(Value::Null), // set-enabled reply
            Ok(json!({"extensions": [{"extension": {"name": "dev"}, "enabled": false}]})),
            Ok(Value::Null), // add reply
            Ok(json!({"extensions": []})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.set_extension_enabled("dev".to_string(), false);
        g.add_extension(r#"{"name": "builtin://x"}"#.to_string(), true);

        assert_eq!(
            rec.events(),
            vec![
                Ev::Extensions("[{\"extension\":{\"name\":\"dev\"},\"enabled\":false}]".to_string()),
                Ev::Extensions("[]".to_string()),
            ]
        );
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/config/extensions/set-enabled", json!({"configKey": "dev", "enabled": false})),
                ("_goose/unstable/config/extensions/list", json!({})),
                ("_goose/unstable/config/extensions/add", json!({"extension": {"name": "builtin://x"}, "enabled": true})),
                ("_goose/unstable/config/extensions/list", json!({})),
            ],
        );
    }

    #[test]
    fn grouse_tools_stdio_install_pins_the_same_release_and_uses_an_absolute_command() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![Ok(Value::Null), Ok(json!({"extensions": []}))]);
        let (g, _rec) = harness(stub.clone());

        g.install_grouse_tools_stdio();

        let spec = format!(
            "git+https://github.com/ccgauvin94/grouse.git@v{}#subdirectory=server/grouse-tools",
            crate::version::GROUSE_VERSION,
        );
        assert_calls(
            &stub,
            &[
                (
                    "_goose/unstable/config/extensions/add",
                    json!({
                        "extension": {
                            "type": "mcp",
                            "server": {
                                "type": "stdio",
                                "name": "grouse-tools",
                                "command": "/usr/bin/env",
                                "args": ["uvx", "--from", spec, "grouse-tools"],
                            },
                            "description": "Grouse: files, notifications, ask_user, My Day and threads",
                            "timeout": 300,
                            "env": [{"name": "ASSISTANT_STATE_URL", "value": "http://assistant-state:8765"}],
                            "envKeys": ["ASSISTANT_STATE_TOKEN", "GOOSE_SERVER__SECRET_KEY"],
                        },
                        "enabled": true,
                    }),
                ),
                ("_goose/unstable/config/extensions/list", json!({})),
            ],
        );
    }

    #[test]
    fn malformed_extension_json_reports_an_error_instead_of_waiting_for_a_re_list() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        let (g, rec) = harness(stub.clone());

        g.session_extensions_add("s1".to_string(), "not json".to_string());
        g.add_extension("not json".to_string(), true);

        assert_eq!(
            rec.events(),
            vec![
                Ev::Error(
                    "_goose/unstable/session/extensions/add".to_string(),
                    "invalid extension JSON".to_string(),
                ),
                Ev::Error(
                    "_goose/unstable/config/extensions/add".to_string(),
                    "invalid extension JSON".to_string(),
                ),
            ]
        );
        assert_calls(&stub, &[]);
    }

    #[test]
    fn session_extensions_add_relists_tools_and_extensions() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![
            Ok(Value::Null), // add reply
            Ok(json!({"tools": [{"name": "shell__run"}]})),
            Ok(json!({"extensions": [{"name": "dev"}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.session_extensions_add("s1".to_string(), r#"{"name": "dev"}"#.to_string());

        assert_eq!(
            rec.events(),
            vec![
                Ev::Tools("s1".to_string(), "[{\"name\":\"shell__run\"}]".to_string()),
                Ev::SessionExtensions("s1".to_string(), "[{\"name\":\"dev\"}]".to_string()),
            ]
        );
        assert_calls(
            &stub,
            &[
                ("_goose/unstable/session/extensions/add", json!({"sessionId": "s1", "extension": {"name": "dev"}})),
                ("_goose/unstable/tools/list", json!({"sessionId": "s1"})),
                ("_goose/unstable/session/extensions/list", json!({"sessionId": "s1"})),
            ],
        );
    }

    /// The sheet's third list, and the reason it exists: a chat can only be shown an
    /// extension it does NOT have by asking its OWN server for the catalog. A roam chat
    /// therefore asks its peer — asking the main connection answered with the wrong
    /// server's config.yaml, or with nothing at all on a client that only talks to peers.
    #[test]
    fn extension_catalog_asks_the_server_that_owns_the_chat() {
        let _guard = TEST_LOCK.lock();
        let main = StubConn::new();
        let peer = StubConn::new();
        peer.script(vec![Ok(json!({"extensions": [{"configKey": "attachments"}]}))]);
        let peer_conn: Arc<dyn RpcConn> = peer.clone();
        spine::register_peer_resolver(Arc::new(move |_id: &str| Some(peer_conn.clone())));
        let (g, rec) = harness(main.clone());

        g.extension_catalog("roam:phaethon:20261106_96".to_string());

        assert_calls(&peer, &[("_goose/unstable/config/extensions/list", json!({}))]);
        assert!(main.calls().is_empty(), "the main connection must not be asked");
        match rec.events().as_slice() {
            [Ev::ExtensionCatalog(sid, payload)] => {
                assert_eq!(sid, "roam:phaethon:20261106_96");
                let parsed: Value = serde_json::from_str(payload).unwrap();
                assert_eq!(parsed, json!([{"configKey": "attachments"}]));
            }
            other => panic!("expected one on_extension_catalog, got {other:?}"),
        }
        spine::register_peer_resolver(Arc::new(|_id: &str| None));
    }

    /// A local chat's catalog is the main connection's config.yaml — the same rows the
    /// settings screen edits, so the sheet and the settings cannot disagree about a
    /// local server.
    #[test]
    fn extension_catalog_asks_the_main_connection_for_a_local_chat() {
        let _guard = TEST_LOCK.lock();
        spine::register_peer_resolver(Arc::new(|_id: &str| None));
        let stub = StubConn::new();
        stub.script(vec![Ok(json!({"extensions": [{"configKey": "developer"}]}))]);
        let (g, rec) = harness(stub.clone());

        g.extension_catalog("20261106_96".to_string());

        assert_calls(&stub, &[("_goose/unstable/config/extensions/list", json!({}))]);
        match rec.events().as_slice() {
            [Ev::ExtensionCatalog(sid, _)] => assert_eq!(sid, "20261106_96"),
            other => panic!("expected one on_extension_catalog, got {other:?}"),
        }
    }

    /// Pins the wire shape goose now requires: remove is keyed by `extensionKey`
    /// (the old `name` param is rejected with "missing field `extensionKey`").
    #[test]
    fn session_extensions_remove_sends_extension_key() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![Ok(Value::Null)]);
        let (g, rec) = harness(stub.clone());

        g.session_extensions_remove("s1".to_string(), "extensionmanager".to_string());

        assert!(rec.events().is_empty()); // remove does not re-list; the paired add does
        assert_calls(
            &stub,
            &[("_goose/unstable/session/extensions/remove",
               json!({"sessionId": "s1", "extensionKey": "extensionmanager"}))],
        );
    }

    /// The tools sheet shows display names; the server keys the session list by
    /// goose's `name_to_key`. Passing the name straight through is what made the
    /// Attachments toggle answer "Extension 'Attachments' not found".
    #[test]
    fn session_extensions_remove_normalises_a_display_name_to_its_key() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![Ok(Value::Null), Ok(Value::Null), Ok(Value::Null)]);
        let (g, _rec) = harness(stub.clone());

        g.session_extensions_remove("s1".to_string(), "Attachments".to_string());
        g.session_extensions_remove("s1".to_string(), "Extension Manager".to_string());
        g.session_extensions_remove("s1".to_string(), "Top Of Mind".to_string());

        assert_calls(
            &stub,
            &[
                (
                    "_goose/unstable/session/extensions/remove",
                    json!({"sessionId": "s1", "extensionKey": "attachments"}),
                ),
                (
                    "_goose/unstable/session/extensions/remove",
                    json!({"sessionId": "s1", "extensionKey": "extensionmanager"}),
                ),
                (
                    "_goose/unstable/session/extensions/remove",
                    json!({"sessionId": "s1", "extensionKey": "topofmind"}),
                ),
            ],
        );
    }

    #[test]
    fn extension_key_of_mirrors_goose_name_to_key() {
        assert_eq!(extension_key_of("Attachments"), "attachments");
        assert_eq!(extension_key_of("Extension Manager"), "extensionmanager");
        assert_eq!(extension_key_of("attachments"), "attachments");
        assert_eq!(extension_key_of("a.b/c"), "a_b_c");
    }

    #[test]
    fn list_tools_emits_names_and_session_extensions_list_emits_payload() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![
            Ok(json!({"tools": [{"name": "a__b"}, {"name": "c__d"}]})),
            Ok(json!({"extensions": [{"name": "e1"}, {"server": {"name": "e2"}}]})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.list_tools("s1".to_string());
        g.session_extensions_list("s1".to_string());

        assert_eq!(
            rec.events(),
            vec![
                Ev::Tools("s1".to_string(), "[{\"name\":\"a__b\"},{\"name\":\"c__d\"}]".to_string()),
                Ev::SessionExtensions("s1".to_string(), "[{\"name\":\"e1\"},{\"server\":{\"name\":\"e2\"}}]".to_string()),
            ]
        );
    }

    // -----------------------------------------------------------------------
    // Session intents & direct tools
    // -----------------------------------------------------------------------

    #[test]
    fn steer_uses_active_session_and_expected_run_id() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![Ok(Value::Null)]);
        let (g, _rec) = harness(stub.clone());

        g.steer("hello".to_string(), "run-9".to_string());

        assert_calls(
            &stub,
            &[(
                "_goose/unstable/session/steer",
                json!({"sessionId": "s1", "prompt": [{"type": "text", "text": "hello"}], "expectedRunId": "run-9"}),
            )],
        );
    }

    #[test]
    fn steer_without_conn_or_session_is_a_noop() {
        let _guard = TEST_LOCK.lock();
        spine::set_current_conn(None);
        let rec = Arc::new(RecordingListener::default());
        let g = GrouseUnstable::new(Box::new(rec.clone()));

        g.steer("hello".to_string(), "run-9".to_string());

        assert!(rec.events().is_empty(), "no conn -> nothing sent, no event");
    }

    #[test]
    fn steer_without_session_emits_not_ready_error() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new(); // no session bound
        let (g, rec) = harness(stub.clone());

        g.steer("hello".to_string(), "run-9".to_string());

        assert_eq!(
            rec.events(),
            vec![Ev::Error(
                "_goose/unstable/session/steer".to_string(),
                "not ready — no session".to_string()
            )]
        );
        assert!(stub.calls().is_empty(), "nothing may hit the wire without a session");
    }

    #[test]
    fn steer_routes_roam_owned_active_session_to_peer() {
        let _guard = TEST_LOCK.lock();
        // The active chat belongs to a roam peer (roam:<label>:<id> session).
        let main = StubConn::new();
        main.set_session("roam:p1:s1");
        let peer = StubConn::new();
        peer.set_session("roam:p1:s1");
        peer.script(vec![Ok(Value::Null)]);
        let resolver_peer = peer.clone();
        spine::register_peer_resolver(Arc::new(move |sid: &str| {
            if sid == "roam:p1:s1" {
                Some(resolver_peer.clone())
            } else {
                None
            }
        }));
        let (g, _rec) = harness(main.clone());

        g.steer("hello".to_string(), "run-9".to_string());

        // RC-5 regression: steer must route to the OWNING peer, never inject
        // into the main connection's (wrong) conversation.
        assert!(main.calls().is_empty(), "roam-owned steer must not hit the main connection");
        assert_calls(
            &peer,
            &[(
                "_goose/unstable/session/steer",
                json!({
                    "sessionId": "roam:p1:s1",
                    "prompt": [{"type": "text", "text": "hello"}],
                    "expectedRunId": "run-9",
                }),
            )],
        );
        // Restore the neutral resolver so other tests are unaffected.
        spine::register_peer_resolver(Arc::new(
            |_: &str| -> Option<Arc<dyn RpcConn>> { None },
        ));
    }

    #[test]
    fn export_and_session_info_emit_payloads() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"data": "{\"messages\":[]}"})),
            Ok(json!({"session": {"updatedAt": "2026-01-01", "_meta": {"messageCount": 3}}})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.export_session("s1".to_string());
        g.session_info("s1".to_string());

        assert_eq!(
            rec.events(),
            vec![
                Ev::Export("{\"messages\":[]}".to_string()),
                Ev::SessionProbe("s1".to_string(), "2026-01-01".to_string(), 3),
            ]
        );
    }

    #[test]
    fn resources_read_extracts_first_text_and_clears_marker_on_error() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"result": {"contents": [
                {"uri": "u", "mimeType": "text/html", "text": ""},
                {"uri": "u", "mimeType": "text/html", "text": "<html>app</html>"}
            ]}})),
            Err(err()),
        ]);
        let (g, rec) = harness(stub.clone());

        g.resources_read("s1".to_string(), "charts/sankey".to_string(), "autovisualiser".to_string());
        g.resources_read("s1".to_string(), "charts/radar".to_string(), "autovisualiser".to_string());

        assert_eq!(
            rec.events(),
            vec![
                Ev::AppResource("autovisualiser|charts/sankey".to_string(), "<html>app</html>".to_string()),
                // Failed fetch clears the in-flight marker with empty html — no error bubble.
                Ev::AppResource("autovisualiser|charts/radar".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn parse_tool_call_reply_is_the_one_decoder_for_all_three_consumers() {
        // Block concatenation, both error spellings and the JSON payload all
        // come out of the same reply. The payload's first-block fallback keeps
        // the attachment reader's old behaviour on multi-block replies.
        let (text, is_error, payload) = parse_tool_call_reply(&json!({
            "content": [
                {"type": "text", "text": r#"{"bytes":4}"#},
                {"type": "image", "data": "ignored"},
                {"type": "text", "text": "trailing"},
            ],
            "isError": false,
        }));
        assert_eq!(text, r#"{"bytes":4}trailing"#);
        assert!(!is_error);
        assert_eq!(payload, Some(json!({"bytes": 4})));

        let (text, is_error, payload) = parse_tool_call_reply(&json!({
            "content": [{"type": "text", "text": "nope"}],
            "is_error": true,
        }));
        assert_eq!(text, "nope");
        assert!(is_error);
        assert_eq!(payload, None);

        let (text, is_error, payload) = parse_tool_call_reply(&json!({}));
        assert!(text.is_empty());
        assert!(!is_error);
        assert_eq!(payload, None);
    }

    #[test]
    fn project_tools_use_hidden_auto_sessions_and_canonical_names() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"sessionId": "hidden-1"})),
            Ok(Value::Null),
            Ok(json!({
                "content": [{"type": "text", "text": "{\"found\":true,\"content\":\"x\",\"version\":2}"}]
            })),
        ]);
        let (g, _rec) = harness(stub.clone());
        g.set_projects_enabled(true);
        g.project_instructions_read("s1".to_string(), "alpha".to_string());

        assert_calls(
            &stub,
            &[
                ("session/new", crate::tasks::new_session_params("/")),
                ("session/set_mode", crate::tasks::set_mode_params("hidden-1", "auto")),
                (
                    "_goose/unstable/tools/call",
                    crate::grouse_tools::params(
                        "hidden-1",
                        crate::grouse_tools::ToolGroup::Projects,
                        "project_instructions_read",
                        json!({"projectId": "alpha"}),
                    ),
                ),
            ],
        );
    }

    #[test]
    fn project_gate_requires_the_master_and_grouse_tools_switches() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        let (g, rec) = harness(stub.clone());
        g.set_project_gates(false, true, true);
        g.project_instructions_read("s1".to_string(), "alpha".to_string());
        g.set_project_gates(true, false, true);
        g.project_memory_read("s1".to_string(), "alpha".to_string(), "notes".to_string());
        assert_eq!(
            rec.events(),
            vec![
                Ev::ToolResult("project tools are disabled".to_string(), true),
                Ev::ToolResult("project tools are disabled".to_string(), true),
            ]
        );
        assert_calls(&stub, &[]);
    }

    #[test]
    fn project_tool_error_keeps_hidden_session_for_next_call() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"sessionId": "hidden-1"})),
            Ok(Value::Null),
            Ok(json!({
                "content": [{"type": "text", "text": "version conflict"}],
                "isError": true
            })),
            Ok(json!({
                "content": [{"type": "text", "text": r#"{"found":true,"content":"x","version":2}"#}]
            })),
        ]);
        let (g, rec) = harness(stub.clone());
        g.set_project_gates(true, true, true);
        g.project_instructions_read("s1".to_string(), "alpha".to_string());
        g.project_instructions_read("s1".to_string(), "alpha".to_string());

        let events = rec.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], Ev::ToolResult(_, true)));
        assert!(matches!(&events[1], Ev::ToolResult(_, false)));
        let calls = stub.calls();
        assert_eq!(calls.len(), 4, "the second call must reuse hidden-1");
        assert_eq!(calls[2].0, "_goose/unstable/tools/call");
        assert_eq!(calls[3].0, "_goose/unstable/tools/call");
        assert_eq!(calls[2].1["sessionId"], json!("hidden-1"));
        assert_eq!(calls[3].1["sessionId"], json!("hidden-1"));
    }

    #[test]
    fn project_host_failure_evicts_the_session_and_backs_off() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"sessionId": "hidden-1"})),
            Ok(Value::Null),
            Err(err()),
        ]);
        let (g, rec) = harness(stub.clone());
        g.set_project_gates(true, true, true);
        g.project_instructions_read("s1".to_string(), "alpha".to_string());
        g.project_instructions_read("s1".to_string(), "alpha".to_string());

        let events = rec.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[1],
            Ev::ToolResult(text, true) if text.contains("retrying shortly")
        ));
        assert_eq!(stub.calls().len(), 3, "the retry must not mint another agent");
    }

    #[test]
    fn tools_call_named_sends_extension_name_and_propagates_is_error() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.script(vec![
            Ok(json!({"content": [{"type": "text", "text": "out1"}, {"type": "text", "text": "out2"}]})),
            Ok(json!({"content": [{"type": "text", "text": "nope"}], "isError": true})),
            Err(err()),
        ]);
        let (g, rec) = harness(stub.clone());

        g.tools_call_named(
            "s1".to_string(), "shell".to_string(), "shell__run".to_string(),
            r#"{"cmd":"echo hi"}"#.to_string(),
        );
        g.tools_call_named(
            "s1".to_string(), "shell".to_string(), "shell__run".to_string(),
            r#"{"cmd":"boom"}"#.to_string(),
        );
        g.tools_call_named(
            "s1".to_string(), "shell".to_string(), "shell__run".to_string(),
            r#"{"cmd":"lost"}"#.to_string(),
        );

        assert_eq!(
            rec.events(),
            vec![
                Ev::ToolResult("out1out2".to_string(), false),
                Ev::ToolResult("nope".to_string(), true),
                Ev::ToolResult("boom".to_string(), true),
            ]
        );
        let params = json!({
            "sessionId": "s1", "extensionName": "shell", "name": "shell__run",
        });
        let calls = stub.calls();
        assert_eq!(calls.len(), 3);
        for (method, got) in &calls {
            assert_eq!(method, "_goose/unstable/tools/call");
            let mut expected = params.clone();
            let args = got.get("arguments").expect("required arguments field").clone();
            expected["arguments"] = args;
            assert_eq!(got, &expected);
        }
        assert_eq!(calls[0].1["arguments"], json!({"cmd": "echo hi"}));
        assert_eq!(calls[1].1["arguments"], json!({"cmd": "boom"}));
    }

    #[test]
    fn deprecated_tools_call_fails_loudly_without_sending_invalid_params() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        let (g, rec) = harness(stub.clone());

        g.tools_call(
            "s1".to_string(), "shell__run".to_string(), r#"{"cmd":"echo hi"}"#.to_string(),
        );
        g.tools_call_named(
            "s1".to_string(), String::new(), "shell__run".to_string(),
            r#"{"cmd":"echo hi"}"#.to_string(),
        );

        assert_eq!(rec.events(), vec![
            Ev::ToolResult("extensionName is required".to_string(), true),
            Ev::ToolResult("extensionName is required".to_string(), true),
        ]);
        assert_calls(&stub, &[]);
    }

    #[test]
    fn tools_call_guards_answer_the_caller() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        let (g, rec) = harness(stub.clone());

        // Malformed args: the caller still gets an error on_tool_result (the
        // client FIFO pairs every tools_call with a reply; a silent return
        // stalls it forever).
        g.tools_call_named(
            "s1".to_string(), "shell".to_string(), "shell".to_string(), "not json".to_string(),
        );

        assert_eq!(rec.events(), vec![Ev::ToolResult(
            "tools/call: arguments were not valid JSON".to_string(), true)]);
        // Nothing reached the server.
        assert_calls(&stub, &[]);
    }

    // -----------------------------------------------------------------------
    // Session-bound calls need a session (grouse#20)
    // -----------------------------------------------------------------------

    /// A chat can be on screen with NO session bound (a rejected `session/load`
    /// leaves none). Every session-scoped RPC would then fail server-side, three
    /// of them for one toggle: refuse once instead, and send nothing.
    #[test]
    fn session_bound_calls_refuse_without_an_open_session() {
        let _guard = TEST_LOCK.lock();
        for session in ["" , "s1"] {
            let stub = StubConn::new(); // nothing bound
            let (g, rec) = harness(stub.clone());

            g.list_tools(session.to_string());
            g.session_extensions_list(session.to_string());
            g.session_extensions_add(session.to_string(), r#"{"name":"x"}"#.to_string());
            g.session_extensions_remove(session.to_string(), "x".to_string());

            let errors: Vec<Ev> = rec
                .events()
                .into_iter()
                .filter(|e| matches!(e, Ev::Error(..)))
                .collect();
            assert_eq!(errors.len(), 4, "one refusal per call, not one per RPC: {errors:?}");
            for e in &errors {
                let Ev::Error(_, message) = e else { unreachable!() };
                assert!(message.contains("no session open"), "names the cause: {message}");
            }
            assert_calls(&stub, &[], );
        }
    }

    /// The add's re-lists are CONSEQUENCES of the add. When it fails, firing them
    /// reported the same failure twice more — one toggle, three popups.
    #[test]
    fn a_failed_extension_add_does_not_re_list() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![Err(err())]);
        let (g, rec) = harness(stub.clone());

        g.session_extensions_add("s1".to_string(), r#"{"name":"x"}"#.to_string());

        match rec.events().as_slice() {
            [Ev::Error(method, _)] => assert_eq!(method, "_goose/unstable/session/extensions/add"),
            other => panic!("expected exactly one on_error, got {other:?}"),
        }
        assert_calls(
            &stub,
            &[(
                "_goose/unstable/session/extensions/add",
                json!({"sessionId": "s1", "extension": {"name": "x"}}),
            )],
        );
    }

    /// The happy path still re-lists both families, in order (the desktop relies
    /// on the add being the moment the session's tool set is current).
    #[test]
    fn a_successful_extension_add_re_lists_tools_and_extensions() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![
            Ok(json!({})),
            Ok(json!({"tools": []})),
            Ok(json!({"extensions": []})),
        ]);
        let (g, rec) = harness(stub.clone());

        g.session_extensions_add("s1".to_string(), r#"{"name":"x"}"#.to_string());

        assert_calls(
            &stub,
            &[
                (
                    "_goose/unstable/session/extensions/add",
                    json!({"sessionId": "s1", "extension": {"name": "x"}}),
                ),
                ("_goose/unstable/tools/list", json!({"sessionId": "s1"})),
                (
                    "_goose/unstable/session/extensions/list",
                    json!({"sessionId": "s1"}),
                ),
            ],
        );
        assert!(
            !rec.events().iter().any(|e| matches!(e, Ev::Error(..))),
            "a clean add reports no error: {:?}",
            rec.events()
        );
    }

    #[test]
    fn rpc_failure_emits_on_error_for_foreground_intents() {
        let _guard = TEST_LOCK.lock();
        let stub = StubConn::new();
        stub.set_session("s1");
        stub.script(vec![Err(err())]);
        let (g, rec) = harness(stub.clone());

        g.steer("hello".to_string(), "run-9".to_string());

        match rec.events().as_slice() {
            [Ev::Error(method, message)] => {
                assert_eq!(method, "_goose/unstable/session/steer");
                assert!(message.contains("boom"), "error text must reach the UI: {message}");
            }
            other => panic!("expected one on_error, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Server-request answers (pure builders — the parked responder lives in spine)
    // -----------------------------------------------------------------------

    #[test]
    fn recipe_params_request_forwards_parameters_owner_and_reply_key() {
        let _guard = TEST_LOCK.lock();
        let rec = Arc::new(RecordingListener::default());
        let owner = SessionOwner { kind: "roam".into(), label: "desk".into() };

        GrouseUnstable::dispatch_server_request(
            &rec,
            "_goose/unstable/session/recipe/request-params",
            owner.clone(),
            "req-42".into(),
            json!({"parameters": [{"key": "topic", "default": "goose", "input_type": "string"}]}),
        );

        assert_eq!(
            rec.events(),
            vec![Ev::RecipeParams(
                owner,
                "req-42".into(),
                "[{\"key\":\"topic\",\"default\":\"goose\",\"input_type\":\"string\"}]".to_string()
            )],
            "the form, its asking wire and its reply key all ride on_recipe_params"
        );
    }

    #[test]
    fn elicitation_request_forwards_schema_owner_and_reply_key() {
        let _guard = TEST_LOCK.lock();
        let rec = Arc::new(RecordingListener::default());
        let owner = SessionOwner { kind: "main".into(), label: String::new() };

        GrouseUnstable::dispatch_server_request(
            &rec,
            "elicitation/create",
            owner.clone(),
            "req-43".into(),
            json!({
                "mode": "form",
                "sessionId": "s-main",
                "requestedSchema": {"title": "Ask", "properties": {}}
            }),
        );

        assert_eq!(
            rec.events(),
            vec![Ev::Elicitation(
                owner,
                "req-43".into(),
                "{\"title\":\"Ask\",\"properties\":{}}".to_string(),
                "s-main".to_string()
            )],
            "the requestedSchema, its owner, its reply key and its owning chat ride on_elicitation"
        );
    }

    #[test]
    fn elicitation_session_id_is_prefixed_for_a_roam_peer() {
        let _guard = TEST_LOCK.lock();
        let rec = Arc::new(RecordingListener::default());
        let owner = SessionOwner { kind: "roam".into(), label: "desk".into() };

        GrouseUnstable::dispatch_server_request(
            &rec,
            "elicitation/create",
            owner.clone(),
            "req-44".into(),
            json!({"mode": "form", "sessionId": "abc123", "requestedSchema": {}}),
        );

        assert_eq!(
            rec.events(),
            vec![Ev::Elicitation(
                owner,
                "req-44".into(),
                "{}".to_string(),
                "roam:desk:abc123".to_string()
            )],
            "a peer's raw ACP session id becomes the display id the client can open"
        );
    }

    #[test]
    fn goose_custom_notifications_forward_status_and_usage() {
        let _guard = TEST_LOCK.lock();
        let rec = Arc::new(RecordingListener::default());

        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"update": {"sessionUpdate": "status_message", "status": {"message": "compacting history…"}}}),
        );
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"update": {"sessionUpdate": "message_usage", "usage": {
                "outputTokens": 120, "elapsedMs": 3400, "timeToFirstTokenMs": 220, "cost": 0.0042
            }}}),
        );
        // Direct/raw form (no {update: ...} wrapper) is tolerated, matching the desktop.
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"sessionUpdate": "status_message", "status": {"message": "raw"}}),
        );
        // Other notifications are ignored by the shim.
        GrouseUnstable::dispatch_notification(
            &rec,
            "session/update",
            json!({"update": {"sessionUpdate": "agent_message_chunk"}}),
        );

        assert_eq!(
            rec.events(),
            vec![
                Ev::CompactionStatus("compacting history…".to_string()),
                Ev::MessageUsage(120, 3400, 220, 0.0042),
                Ev::CompactionStatus("raw".to_string()),
            ]
        );
    }

    #[test]
    fn goose_custom_notifications_are_session_gated_and_usage_is_bridged() {        let _guard = TEST_LOCK.lock();
        let rec = Arc::new(RecordingListener::default());

        // A session-keyed status arrives; the resolver names a DIFFERENT chat.
        // Backgrounded/scheduled sessions (goose's own jobs compact constantly)
        // must not paint "compacting" onto whatever the user is reading.
        crate::spine::register_active_session_resolver(Arc::new(|| Some("s-on-screen".to_string())));
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"sessionId": "s-bg", "update": {"sessionUpdate": "status_message",
                   "status": {"message": "goose is compacting the conversation..."}}}),
        );
        assert!(rec.events().is_empty(), "backgrounded session: dropped");

        // The displayed session: delivered — and the usage_update bridges to
        // on_usage with the camelCase fields goose serializes.
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"sessionId": "s-on-screen", "update": {"sessionUpdate": "usage_update",
                   "used": 1234, "contextLimit": 100000, "accumulatedCost": 0.5}}),
        );
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"sessionId": "s-on-screen", "update": {"sessionUpdate": "status_message",
                   "status": {"message": "goose is compacting the conversation..."}}}),
        );
        // Sessionless payloads (older servers) pass through untouched.
        GrouseUnstable::dispatch_notification(
            &rec,
            "_goose/unstable/session/update",
            json!({"update": {"sessionUpdate": "status_message",
                   "status": {"message": "Exceeded auto-compact threshold of 70%. ..."}}}),
        );

        assert_eq!(
            rec.events(),
            vec![
                Ev::Usage(1234, 100000, 0.5),
                Ev::CompactionStatus("goose is compacting the conversation...".to_string()),
                Ev::CompactionStatus("Exceeded auto-compact threshold of 70%. ...".to_string()),
            ]
        );

        // Put the resolver back to neutral: the static is process-global and the
        // resolver's steer tests read it (None = fall through to no session).
        crate::spine::register_active_session_resolver(Arc::new(|| None::<String>));
    }

    #[test]
    fn recipe_params_answer_shape() {
        assert_eq!(
            GrouseUnstable::recipe_params_answer("submit", r#"{"param1":"v1"}"#),
            json!({"action": "submit", "values": {"param1": "v1"}})
        );
        assert_eq!(
            GrouseUnstable::recipe_params_answer("cancel", "not json"),
            json!({"action": "cancel", "values": {}}),
            "unparseable values degrade to an empty map, never a string"
        );
    }

    #[test]
    fn elicitation_answer_shape() {
        assert_eq!(
            GrouseUnstable::elicitation_answer("accept", r#"{"q1":"a1"}"#),
            json!({"action": "accept", "content": {"q1": "a1"}})
        );
        assert_eq!(
            GrouseUnstable::elicitation_answer("decline", ""),
            json!({"action": "decline"}),
            "decline/cancel carry no content object"
        );
    }
}
