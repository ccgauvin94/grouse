// SPDX-License-Identifier: AGPL-3.0-or-later

//! The wire send/receive seams and the SDK client wiring. Everything here
//! dispatches into the re-exported `Conn` methods; no protocol behavior changed.

use super::*;

impl Conn {
    /// Synchronous request/reply. Safe from any thread: on a UI thread it
    /// parks on the core runtime until the response is dispatched; inside the
    /// runtime it uses `block_in_place`. Async callers use [`Conn::rpc_async`].
    /// Both go through the shared `session::rpc_timeout` policy — a hung
    /// host may pin an intent, never the calling thread.
    pub fn rpc(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        let conn = self.clone();
        let method = method.to_string();
        let fut = async move { conn.rpc_async(&method, params).await };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => tokio::task::block_in_place(move || handle.block_on(fut)),
            Err(_) => self.inner.runtime.block_on(fut),
        }
    }

    pub(crate) async fn rpc_async(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        // `session::request` calls back through `ChatEndpoint::request`, which
        // is the RAW send — no recursion, and exactly one timeout per RPC.
        crate::session::request(self, method, params).await
    }

    /// The wire send itself. Only [`ChatEndpoint::request`] and the bounded
    /// [`Conn::rpc_async`] call this; everything else gets the timeout policy.
    pub(crate) async fn raw_rpc_async(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, AcpError> {
        crate::session::ensure_rpc_supported(method, self.supports_goose())?;
        if self.is_closing() {
            return Err(Self::cancelled_error());
        }
        let conn = self
            .inner
            .connection
            .lock()
            .clone()
            .ok_or_else(|| AcpError::internal_error().data("not connected"))?;
        let msg = UntypedMessage::new(method, params)?;
        conn.send_request(msg).block_task().await
    }

    /// Fire-and-forget notification (`session/cancel`). Never waits for a
    /// reply (the server answers none).
    pub fn notify(&self, method: &str, params: Value) -> Result<(), AcpError> {
        let conn = self
            .inner
            .connection
            .lock()
            .clone()
            .ok_or_else(|| AcpError::internal_error().data("not connected"))?;
        let msg = UntypedMessage::new(method, params)?;
        conn.send_notification(msg)
    }

    pub(crate) fn dispatch_session_notification(&self, notif: SessionNotification) {
        // The shared pipeline intercepts the hidden summarizer session.
        crate::session::dispatch(self.inner.host.as_ref(), notif);
    }

}
impl RpcConn for Conn {
    fn supports_goose(&self) -> bool {
        Conn::supports_goose(self)
    }

    fn supports_tags(&self) -> bool {
        self
            .server_capabilities()
            .is_some_and(|capabilities| capabilities.supports_tags())
    }

    fn is_ready(&self) -> bool {
        Conn::is_ready(self)
    }

    fn working_dir_updated(&self, session_id: &str, cwd: &str) {
        self.inner.host.working_dir_updated(session_id, cwd);
    }

    fn rpc(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        Conn::rpc(self, method, params)
    }

    fn active_session_id(&self) -> Option<String> {
        Conn::active_session_id(self)
    }

    fn prebind_session(&self, session_id: &str) {
        Conn::prebind_session(self, session_id)
    }
}

impl crate::session::ChatEndpoint for Conn {
    fn request(
        &self,
        method: &str,
        params: Value,
    ) -> futures::future::BoxFuture<'static, Result<Value, AcpError>> {
        let conn = self.clone();
        let method = method.to_string();
        Box::pin(async move {
            // The policy lives in `session::request` around this seam; the raw
            // send also races shutdown so a superseded wire cannot pin an intent.
            conn.race_shutdown(conn.raw_rpc_async(&method, params))
                .await
                .and_then(|reply| reply)
        })
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), AcpError> {
        Conn::notify(self, method, params)
    }

    fn wire_id(&self, display: &str) -> String {
        display.to_string()
    }

    fn accepts_prompt(&self) -> bool {
        self.is_ready() && self.active_session_id().is_some()
    }

    fn label(&self) -> Option<String> {
        None
    }

    fn set_replay_gates(&self, suppress: bool, merge: bool) {
        self.inner.suppress_replay.store(suppress, Ordering::SeqCst);
        self.inner.merge_replay.store(merge, Ordering::SeqCst);
    }

    fn reset_replay_gates(&self) {
        self.inner.suppress_replay.store(false, Ordering::SeqCst);
        self.inner.merge_replay.store(false, Ordering::SeqCst);
    }

    fn is_closing(&self) -> bool {
        Conn::is_closing(self)
    }

    fn cancelled_error(&self) -> AcpError {
        Conn::cancelled_error()
    }

    fn server_capabilities(&self) -> Option<crate::session::ServerCapabilities> {
        Conn::server_capabilities(self)
    }

    fn connection_generation(&self) -> u64 {
        self.generation()
    }

    fn supports_goose(&self) -> bool {
        Conn::supports_goose(self)
    }

    fn is_ready(&self) -> bool {
        Conn::is_ready(self)
    }

    fn supports_load_session(&self) -> bool {
        self
            .server_capabilities()
            .is_some_and(|caps| caps.load_session)
    }

    fn supports_session_delete(&self) -> bool {
        self
            .server_capabilities()
            .is_some_and(|caps| caps.session_delete)
    }
}

/// Wire the SDK `Client` (notification + server-request handlers) to the
/// transport and run the connection until it ends. The handlers dispatch into
/// `conn`; the foreground runs the handshake and then idles until shutdown or
/// transport EOF. Returns when the connection closes.
pub(crate) async fn run_connection(
    conn: Arc<Conn>,
    transport: WsTransport,
) -> Result<(), AcpError> {
    install_crypto_provider();
    let config = conn.inner.config.clone();
    let mut transport = Some(transport);
    let mut enrich_goose = false;
    let mut enrichment_retries = 0u8;
    loop {
        let current_transport = transport.take().unwrap_or_else(|| {
            WsTransport::new(
                &config.host,
                config.port,
                &config.secret_key,
                config.use_tls,
                config.accept_invalid_certs,
                config.ca_cert_pem.clone(),
            )
        });
        let notif_conn = conn.clone();
        let permission_conn = conn.clone();
        let request_conn = conn.clone();
        let notification_conn = conn.clone();
        let handlers = crate::session::ClientHandlers {
            notification: Arc::new(move |notif| notif_conn.dispatch_session_notification(notif)),
            custom_notification: Arc::new(move |method, params| {
                crate::spine::dispatch_custom_notification(
                    method,
                    params,
                    notification_conn.inner.host.owner_id(),
                )
            }),
            permission: Arc::new(move |req, responder| {
                permission_conn.on_permission_request(req, responder)
            }),
            request: Arc::new(move |method, params, responder| {
                request_conn.on_server_request(method, params, responder)
            }),
        };
        let handshake_conn = conn.clone();
        let foreground = move |cx: ConnectionTo<Agent>| -> futures::future::BoxFuture<'static, Result<(), AcpError>> {
            let conn = handshake_conn.clone();
            Box::pin(async move { conn.handshake(cx, enrich_goose).await })
        };
        let result = crate::session::connect_client(current_transport, handlers, foreground).await;
        if let Err(error) = &result {
            if let Some(target) =
                crate::session::goose_enrichment_retry_target_from_error(error)
            {
                // Identity may change between attempts. Permit only the bounded
                // standard → enriched → standard sequence, and invalidate both
                // the old capability snapshot and SDK handle before every retry.
                // No Goose-gated work may observe the previous connection as
                // verified in the meantime.
                if enrichment_retries >= crate::session::MAX_GOOSE_ENRICHMENT_RETRIES
                    || target == enrich_goose
                {
                    return result;
                }
                enrichment_retries += 1;
                conn.set_status(ConnectionStatus::Connecting);
                conn.inner.server_capabilities.lock().take();
                conn.inner.connection.lock().take();
                enrich_goose = target;
                continue;
            }
        }
        return result;
    }
}

/// The transport's TLS uses rustls' `ring` provider (Cargo.toml
/// pins it); `async-tungstenite`'s tokio-rustls feature re-enables the
/// `aws-lc-rs` default, so rustls cannot auto-select. Install `ring`
/// explicitly (once) before any connection builds a `ClientConfig`.
pub(crate) fn install_crypto_provider() {
    use std::sync::OnceLock;
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

