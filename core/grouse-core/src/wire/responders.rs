// SPDX-License-Identifier: AGPL-3.0-or-later

//! Process-wide response registries: parked server requests (recipe params /
//! elicitation), permission owners keyed by tool call id, and the two listener
//! tables. The parked keys and duplicate rejection rules are moved verbatim.

use super::*;

// ---------------------------------------------------------------------------
// Parked server-request responders (recipe-params / elicitation)
// ---------------------------------------------------------------------------

/// Which parked server request a [`respond_*`](crate::GrouseUnstable) intent
/// answers. The two families are separate namespaces in the parked map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PendingRequest {
    /// `_goose/unstable/session/recipe/request-params`
    RecipeParams,
    /// `elicitation/create`
    Elicitation,
}

impl PendingRequest {
    fn prefix(self) -> &'static str {
        match self {
            Self::RecipeParams => "recipe",
            Self::Elicitation => "elicit",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::RecipeParams => "recipe/request-params",
            Self::Elicitation => "elicitation/create",
        }
    }
}

struct ParkedRequest {
    /// Which wire asked. Carried to the listener so the UI never assumes the
    /// form on screen belongs to the chat currently displayed.
    owner: SessionOwner,
    responder: Responder<Value>,
}

static PARKED: std::sync::OnceLock<Mutex<HashMap<(PendingRequest, String, usize), ParkedRequest>>> =
    std::sync::OnceLock::new();

fn parked() -> &'static Mutex<HashMap<(PendingRequest, String, usize), ParkedRequest>> {
    PARKED.get_or_init(|| Mutex::new(HashMap::new()))
}
static NEXT_REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

/// The reply key for one server request. Prefer an id the server actually put
/// in the params; otherwise mint one that is unique across wires and restarts.
/// Either way it is namespaced by the owning wire: two peers can hand out the
/// same server id without one superseding the other's form. Clients treat the
/// result as an opaque string and hand it straight back.
pub(crate) fn elicitation_session_id(owner: &SessionOwner, params: &Value) -> String {
    let raw = params
        .get("sessionId")
        .or_else(|| params.get("session_id"))
        .or_else(|| params.get("session"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with("roam:") {
        return raw.to_string();
    }
    if owner.kind == "roam" && !owner.label.is_empty() {
        format!("roam:{}:{}", owner.label, raw)
    } else {
        raw.to_string()
    }
}

/// Standard ACP elicitation result: `accept` carries a content object;
/// `decline` and `cancel` carry neither.
pub(crate) fn elicitation_answer(action: &str, content: &str) -> Value {
    let mut result = json!({"action": action});
    if !content.trim().is_empty() {
        if let Ok(content) = serde_json::from_str::<Value>(content) {
            result["content"] = content;
        }
    }
    result
}

pub(crate) fn request_id_from_params(kind: PendingRequest, params: &Value, owner: &SessionOwner) -> String {
    const ID_KEYS: [&str; 3] = ["requestId", "request_id", "id"];
    let supplied = ID_KEYS
        .iter()
        .find_map(|key| params.get(key))
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|meta| ID_KEYS.iter().find_map(|key| meta.get(key)))
        });
    let wire = if owner.kind == "roam" {
        owner.label.as_str()
    } else {
        "main"
    };
    let base = match supplied {
        Some(Value::String(id)) if !id.is_empty() => id.clone(),
        Some(Value::Number(id)) => id.to_string(),
        _ => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            format!(
                "{}:{}:{}",
                kind.prefix(),
                nanos,
                NEXT_REQUEST_SEQ.fetch_add(1, Ordering::Relaxed)
            )
        }
    };
    format!("{wire}:{base}")
}

/// Select one owner-scoped registry key. An unscoped caller may answer only
/// when exactly one owner has that request; with colliding ids across Cores,
/// guessing would answer the wrong server's form or permission prompt.
fn select_owner_key<K: Clone>(
    keys: impl Iterator<Item = K>,
    source_owner: Option<usize>,
    owner_of: impl Fn(&K) -> usize,
) -> Option<K> {
    let mut matches = keys.filter(|key| {
        source_owner.is_none_or(|wanted| owner_of(key) == wanted)
    });
    let first = matches.next()?;
    if source_owner.is_none() && matches.next().is_some() {
        return None;
    }
    Some(first)
}

/// Answer exactly one parked server request. An unknown or already-used id
/// returns `false` and leaves every other responder untouched.
pub fn answer_request(
    kind: PendingRequest,
    request_id: &str,
    result: Value,
    source_owner: Option<usize>,
) -> bool {
    let parked_request = {
        let mut parked = parked().lock();
        let key = select_owner_key(
            parked
                .keys()
                .filter(|&(candidate_kind, candidate_id, _)| {
                    *candidate_kind == kind && candidate_id == request_id
                })
                .cloned(),
            source_owner,
            |(_, _, owner)| *owner,
        );
        key.and_then(|key| parked.remove(&key))
    };
    match parked_request {
        Some(ParkedRequest { responder, .. }) => responder.respond(result).is_ok(),
        None => false,
    }
}

// ---------------------------------------------------------------------------
// Permission responders (keyed by tool call, not by whichever peer is active)
// ---------------------------------------------------------------------------

/// How a connection answers one parked `session/request_permission`. The
/// closure captures its owning wire (a `Conn` here, a roam peer there), so the
/// core can route an answer by `tool_call_id` even when the displayed chat is
/// owned by a different connection.
pub(crate) type PermissionAnswer =
    Arc<dyn Fn(&str, PermissionOutcome) -> Result<(), AcpError> + Send + Sync>;
/// How a rejected duplicate tells ITS server there will be no answer. The
/// first registration's responder is never touched.
pub(crate) type PermissionReject = Arc<dyn Fn(AcpError) + Send + Sync>;

/// The SDK responder lives behind a shared slot: the wire's local map and the
/// global owner's answer/duplicate hooks all need to reach the same reply.
pub(crate) type ParkedPermission = Arc<Mutex<Option<Responder<RequestPermissionResponse>>>>;

struct RegisteredPermission {
    owner: String,
    owner_id: usize,
    /// Display session id, namespaced for Roam just like PermissionRequest.
    session_id: String,
    answer: PermissionAnswer,
}

static PERMISSION_OWNERS: std::sync::OnceLock<
    Mutex<HashMap<(String, usize), RegisteredPermission>>,
> = std::sync::OnceLock::new();

fn permission_owners() -> &'static Mutex<HashMap<(String, usize), RegisteredPermission>> {
    PERMISSION_OWNERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Advisory alerts (never lifecycle status) from the global responder tables.
/// Installed by every `Conn` with its listener; the callback is cloned out of
/// the lock so a listener that alerts back cannot deadlock us.
static ALERT_HOOK: Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>> = Mutex::new(None);

pub(crate) fn install_alert_hook(hook: Arc<dyn Fn(String) + Send + Sync>) {
    *ALERT_HOOK.lock() = Some(hook);
}

fn alert(message: impl AsRef<str>) {
    let hook = ALERT_HOOK.lock().clone();
    if let Some(hook) = hook {
        hook(message.as_ref().to_string());
    }
}

/// Register the owner of a permission prompt with an explicit wire identity.
/// Returns `false` when a DIFFERENT live request already owns that tool call
/// id: the duplicate's `reject` hook is called (so its server gets an error),
/// an alert is raised, and the first registration is kept. A tool call id is
/// chosen by the server, so two wires can both send one — the UI must never be
/// handed a prompt whose answer would go to the other wire.
pub(crate) fn register_permission_answer_for(
    tool_call_id: String,
    owner: &str,
    session_id: &str,
    answer: PermissionAnswer,
    reject: Option<PermissionReject>,
    source_owner: usize,
) -> bool {
    let mut owners = permission_owners().lock();
    let key = (tool_call_id.clone(), source_owner);
    if let Some(first) = owners.get(&key) {
        let message = format!(
            "duplicate permission request {tool_call_id} from {owner} (already owned by {})",
            first.owner
        );
        drop(owners);
        if let Some(reject) = reject {
            reject(AcpError::internal_error().data(message.clone()));
        }
        alert(message);
        return false;
    }
    owners.insert(
        key,
        RegisteredPermission {
            owner: owner.to_string(),
            owner_id: source_owner,
            session_id: session_id.to_string(),
            answer,
        },
    );
    true
}

/// Drop the owner registration (answer already sent, prompt cancelled, or wire
/// closed). Safe to call when no entry exists.
pub(crate) fn unregister_permission_answer(tool_call_id: &str, source_owner: usize) {
    permission_owners().lock().remove(&(tool_call_id.to_string(), source_owner));
}

/// Drop only OUR entry: a superseded/closed wire must never cancel a live
/// prompt another connection owns just because the tool call ids collide.
pub(crate) fn unregister_permission_answer_owned(
    tool_call_id: &str,
    owner: &str,
    source_owner: usize,
) {
    let mut owners = permission_owners().lock();
    let key = (tool_call_id.to_string(), source_owner);
    if owners
        .get(&key)
        .map(|entry| entry.owner == owner && entry.owner_id == source_owner)
        .unwrap_or(false)
    {
        owners.remove(&key);
    }
}

/// Answer a permission prompt no matter WHICH connection owns it.
///
/// `Core::respond_permission` used to route by `active_peer()`: a prompt from
/// the main wire could not be answered while a roam chat was displayed, and the
/// answer was silently discarded. The key is the tool call id the UI shows.
pub(crate) fn respond_permission(
    tool_call_id: &str,
    outcome: PermissionOutcome,
    source_owner: Option<usize>,
) -> Result<(), AcpError> {
    let registered = {
        let mut owners = permission_owners().lock();
        let key = select_owner_key(
            owners
                .keys()
                .filter(|&(id, _)| id == tool_call_id)
                .cloned(),
            source_owner,
            |(_, owner)| *owner,
        );
        key.and_then(|key| owners.remove(&key))
    };
    let owner = registered
        .ok_or_else(|| AcpError::internal_error().data("no pending permission request"))?;
    (owner.answer)(tool_call_id, outcome)
}

/// Cancel every parked permission belonging to one display session on one Core.
///
/// The owner scope is essential: tool call ids are server-chosen and may collide
/// across independent Cores.  Do not use an unscoped id lookup here.
pub(crate) fn cancel_permissions_for_session(session_id: &str, source_owner: usize) {
    let answers = {
        let mut owners = permission_owners().lock();
        let keys: Vec<(String, usize)> = owners
            .iter()
            .filter(|((_, owner), entry)| {
                *owner == source_owner && entry.session_id == session_id
            })
            .map(|(key, _)| key.clone())
            .collect();
        keys.into_iter()
            .filter_map(|key| {
                owners.remove(&key).map(|entry| (key.0, entry.answer))
            })
            .collect::<Vec<_>>()
    };
    for (tool_call_id, answer) in answers {
        let _ = answer(&tool_call_id, PermissionOutcome::Cancelled);
    }
}

/// A registered server-request listener (the unstable shim registers one at
/// construction so the UI can opt into answering recipe/elicitation requests).
/// While at least one listener is active the spine parks the request and fans
/// it out; with none it auto-answers (desktop parity).
pub struct ServerRequestListenerGuard {
    entry: Arc<ServerRequestListener>,
}

type ServerRequestFn = Arc<dyn Fn(&str, SessionOwner, String, Value) + Send + Sync>;

struct ServerRequestListener {
    active: AtomicBool,
    owner: std::sync::atomic::AtomicUsize,
    /// Portable Core listeners are fallbacks: an explicitly registered
    /// GrouseUnstable listener for the same owner must handle the request first.
    fallback: bool,
    f: ServerRequestFn,
}

impl ServerRequestListenerGuard {
    /// Bind this listener to an owning Core. Zero remains the standalone
    /// wildcard used by independently constructed/test shims.
    pub fn set_owner(&self, owner: usize) {
        self.entry.owner.store(owner, Ordering::SeqCst);
    }
}

impl Drop for ServerRequestListenerGuard {
    fn drop(&mut self) {
        self.entry.active.store(false, Ordering::SeqCst);
    }
}

/// Register a listener for server→client requests. The spine calls
/// `f(method, owner, request_id, params)` for every parked request: the owner
/// names the asking wire and the id is the ONLY key that answers this exact
/// request. The guard deregisters on drop. `Send + Sync` so it can sit in a
/// uniffi object field.
pub fn register_server_request_listener(
    f: Arc<dyn Fn(&str, SessionOwner, String, Value) + Send + Sync + 'static>,
) -> ServerRequestListenerGuard {
    register_server_request_listener_with_fallback(f, false)
}

/// Register the portable Core listener as a fallback. GrouseUnstable is the
/// explicit listener for both recipe params and elicitation; without it, the
/// Core listener is what makes standard ACP `elicitation/create` usable.
pub(crate) fn register_fallback_server_request_listener(
    f: Arc<dyn Fn(&str, SessionOwner, String, Value) + Send + Sync + 'static>,
) -> ServerRequestListenerGuard {
    register_server_request_listener_with_fallback(f, true)
}

fn register_server_request_listener_with_fallback(
    f: Arc<dyn Fn(&str, SessionOwner, String, Value) + Send + Sync + 'static>,
    fallback: bool,
) -> ServerRequestListenerGuard {
    let entry = Arc::new(ServerRequestListener {
        active: AtomicBool::new(true),
        owner: std::sync::atomic::AtomicUsize::new(0),
        fallback,
        f,
    });
    SERVER_REQUEST_LISTENERS.lock().push(entry.clone());
    ServerRequestListenerGuard { entry }
}

static SERVER_REQUEST_LISTENERS: Mutex<Vec<Arc<ServerRequestListener>>> = Mutex::new(Vec::new());

/// Select the listeners for one asking wire. Explicit listeners win over
/// fallbacks for that owner; fallback listeners are used only when no explicit
/// listener is active. Owner filtering happens before this choice so a shim
/// bound to another Core cannot suppress this Core's portable form.
fn select_server_request_listeners(
    entries: &[Arc<ServerRequestListener>],
    source_owner: usize,
) -> Vec<Arc<ServerRequestListener>> {
    let matching: Vec<Arc<ServerRequestListener>> = entries
        .iter()
        .filter(|entry| {
            entry.active.load(Ordering::SeqCst)
                && (entry.owner.load(Ordering::SeqCst) == 0
                    || entry.owner.load(Ordering::SeqCst) == source_owner)
        })
        .cloned()
        .collect();
    let explicit: Vec<Arc<ServerRequestListener>> = matching
        .iter()
        .filter(|entry| !entry.fallback)
        .cloned()
        .collect();
    if explicit.is_empty() { matching } else { explicit }
}

fn server_request_listeners(source_owner: usize) -> Vec<ServerRequestFn> {
    select_server_request_listeners(&SERVER_REQUEST_LISTENERS.lock(), source_owner)
        .into_iter()
        .map(|entry| entry.f.clone())
        .collect()
}

/// A registered notification listener (the unstable shim registers one for
/// the goose-custom `_goose/unstable/session/update` notifications:
/// `status_message` / `message_usage`). Same guard pattern as
/// [`register_server_request_listener`].
pub struct NotificationListenerGuard {
    entry: Arc<NotificationListener>,
}

struct NotificationListener {
    active: AtomicBool,
    owner: std::sync::atomic::AtomicUsize,
    f: Arc<dyn Fn(&str, Value) + Send + Sync>,
}

impl NotificationListenerGuard {
    pub fn set_owner(&self, owner: usize) {
        self.entry.owner.store(owner, Ordering::SeqCst);
    }
}

impl Drop for NotificationListenerGuard {
    fn drop(&mut self) {
        self.entry.active.store(false, Ordering::SeqCst);
    }
}

/// Register a listener for notifications the spine does not itself dispatch
/// (custom `_goose/...` methods). The spine calls `f(method, params)` for every
/// untyped notification after its own `session/update` dispatch.
pub fn register_notification_listener(
    f: Arc<dyn Fn(&str, Value) + Send + Sync + 'static>,
) -> NotificationListenerGuard {
    let entry = Arc::new(NotificationListener {
        active: AtomicBool::new(true),
        owner: std::sync::atomic::AtomicUsize::new(0),
        f,
    });
    NOTIFICATION_LISTENERS.lock().push(entry.clone());
    NotificationListenerGuard { entry }
}

static NOTIFICATION_LISTENERS: Mutex<Vec<Arc<NotificationListener>>> = Mutex::new(Vec::new());

pub(super) fn notify_listeners(method: &str, params: Value, source_owner: usize) {
    for f in NOTIFICATION_LISTENERS
        .lock()
        .iter()
        .filter(|entry| {
            entry.active.load(Ordering::SeqCst)
                && (entry.owner.load(Ordering::SeqCst) == 0
                    || entry.owner.load(Ordering::SeqCst) == source_owner)
        })
        .map(|entry| entry.f.clone())
    {
        f(method, params.clone());
    }
}

/// Fan a goose-custom notification out to registered slices. Called by the
/// shared client builder's untyped handler on EVERY transport.
pub(crate) fn dispatch_custom_notification(method: &str, params: Value, source_owner: usize) {
    notify_listeners(method, params, source_owner);
}

impl Conn {
    /// Answer this wire's parked prompt without touching the global registry.
    /// The owner closure registered for main-wire prompts calls this, so a
    /// reply cannot remove another wire's registration with the same id.
    pub(crate) fn respond_permission_local(
        &self,
        tool_call_id: &str,
        outcome: PermissionOutcome,
    ) -> Result<(), AcpError> {
        self.inner.permission_ids.lock().remove(tool_call_id);
        let cell = self
            .inner
            .permission
            .lock()
            .remove(tool_call_id)
            .ok_or_else(|| AcpError::internal_error().data("no pending permission request"))?;
        let responder = cell
            .lock()
            .take()
            .ok_or_else(|| AcpError::internal_error().data("permission already answered"))?;
        responder.respond(crate::session::permission_response(outcome)).map_err(|error| {
            AcpError::internal_error().data(format!("permission respond: {error}"))
        })
    }

    /// Answer a parked `session/request_permission` (the UI's
    /// `respond_permission` intent routes through the global owner registry;
    /// this method is the legacy fallback for a responder with no owner entry).
    pub fn respond_permission(
        &self,
        tool_call_id: &str,
        outcome: PermissionOutcome,
    ) -> Result<(), AcpError> {
        unregister_permission_answer_owned(tool_call_id, "main", self.inner.host.owner_id());
        self.inner.permission_ids.lock().remove(tool_call_id);
        self.respond_permission_local(tool_call_id, outcome)
    }

    pub(crate) fn on_permission_request(
        &self,
        req: RequestPermissionRequest,
        responder: Responder<RequestPermissionResponse>,
    ) {
        if self.is_closing() {
            let _ = responder.respond_with_error(Self::cancelled_error());
            return;
        }
        let wire_session = req.session_id.to_string();
        if wire_session.is_empty() {
            let _ = responder.respond_with_error(
                AcpError::internal_error().data("permission request has no session id"),
            );
            return;
        }
        // The request names its session; the bound session is only the chat
        // currently on screen and may belong to a different conversation.
        let display_id = self.inner.host.display_id(&wire_session);
        let request = crate::session::permission_request(&req).on_chat(&display_id, "main");
        let tool_call_id = request.tool_call_id.clone();
        let cell: ParkedPermission = Arc::new(Mutex::new(Some(responder)));
        // `Core::respond_permission` used to route by `active_peer()`: a main
        // wire prompt was unanswerable while a roam chat was on screen. The
        // global registry routes by the id the UI actually shows and keeps the
        // owning wire next to the answer closure. A second prompt with the
        // same id from another wire is rejected and its server told so.
        let owner = self.clone();
        let answer: PermissionAnswer =
            Arc::new(move |id, outcome| owner.respond_permission_local(id, outcome));
        let reject: PermissionReject = {
            let cell = cell.clone();
            Arc::new(move |error| {
                if let Some(responder) = cell.lock().take() {
                    let _ = responder.respond_with_error(error);
                }
            })
        };
        if !register_permission_answer_for(
            tool_call_id.clone(),
            "main",
            &display_id,
            answer,
            Some(reject),
            self.inner.host.owner_id(),
        ) {
            return;
        }
        self.inner.permission.lock().insert(tool_call_id.clone(), cell);
        self.inner.permission_ids.lock().insert(tool_call_id);
        self.inner.listener.on_permission_request(request);
    }

    pub(crate) fn on_server_request(&self, method: &str, params: &Value, responder: Responder<Value>) {
        match method {
            "_goose/unstable/session/recipe/request-params" => {
                self.park_and_notify(PendingRequest::RecipeParams, method, params, responder);
            }
            "elicitation/create" => {
                self.park_and_notify(PendingRequest::Elicitation, method, params, responder);
            }
            _ => {
                // Unknown server request -> a real JSON-RPC error, not a
                // silent empty result (desktop serverRequest fallback).
                let _ = responder.respond_with_error(
                    AcpError::method_not_found()
                        .data(format!("not supported by this client: {method}")),
                );
            }
        }
    }

    pub(crate) fn park_and_notify(
        &self,
        kind: PendingRequest,
        method: &str,
        params: &Value,
        responder: Responder<Value>,
    ) {
        park_server_request_on(
            kind,
            method,
            params,
            SessionOwner { kind: "main".into(), label: String::new() },
            responder,
            self.inner.host.owner_id(),
        );
    }

}

/// Park a server request with the wire that raised it and return the reply key
/// handed to the UI. With no listener the request is auto-answered (recipe
/// defaults) or declined — desktop parity — and no key is emitted.
pub(crate) fn park_server_request_on(
    kind: PendingRequest,
    method: &str,
    params: &Value,
    owner: SessionOwner,
    responder: Responder<Value>,
    source_owner: usize,
) -> String {
    let listeners = server_request_listeners(source_owner);
    if listeners.is_empty() {
        match kind {
            PendingRequest::RecipeParams => {
                let values = params
                    .get("parameters")
                    .and_then(Value::as_array)
                    .map(|parameters| {
                        parameters
                            .iter()
                            .filter_map(|p| {
                                let obj = p.as_object()?;
                                let key = obj.get("key")?.as_str()?.to_string();
                                let default = obj.get("default").cloned().unwrap_or(Value::Null);
                                Some((key, default))
                            })
                            .collect::<Map<String, Value>>()
                    })
                    .unwrap_or_default();
                let _ = responder.respond(json!({ "action": "submit", "values": values }));
            }
            PendingRequest::Elicitation => {
                let _ = responder.respond_with_error(
                    AcpError::method_not_found()
                        .data("elicitation/create not supported by this client"),
                );
            }
        }
        return String::new();
    }
    let request_id = request_id_from_params(kind, params, &owner);
    let previous = parked().lock().insert(
        (kind, request_id.clone(), source_owner),
        ParkedRequest { owner: owner.clone(), responder },
    );
    // The server can repeat a request id. Supersede only the SAME key (family
    // + id); a different id keeps its own responder, so a form answered late
    // can no longer reply to whichever request happened to arrive last.
    if let Some(ParkedRequest { owner: previous_owner, responder: previous_responder }) = previous {
        let _ = previous_responder.respond_with_error(
            AcpError::internal_error()
                .data(format!("superseded by a newer {} request", kind.label())),
        );
        alert(format!(
            "superseded unanswered {} request {request_id} from {}",
            kind.label(),
            previous_owner.kind
        ));
    }
    for f in listeners {
        f(method, owner.clone(), request_id.clone(), params.clone());
    }
    request_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unscoped_selection_rejects_collisions_but_preserves_one_owner() {
        let keys = [("shared", 101), ("shared", 202)];
        assert_eq!(
            select_owner_key(keys.iter().cloned(), None, |(_, owner)| *owner),
            None
        );
        assert_eq!(
            select_owner_key(keys.iter().cloned(), Some(101), |(_, owner)| *owner),
            Some(("shared", 101))
        );
        assert_eq!(
            select_owner_key(keys[..1].iter().cloned(), None, |(_, owner)| *owner),
            Some(("shared", 101))
        );
    }
}

