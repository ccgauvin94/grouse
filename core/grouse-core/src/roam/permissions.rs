// SPDX-License-Identifier: AGPL-3.0-or-later

//! Peer-side permission and server-request responders. The registry keys
//! and rejection behavior live in `crate::spine::responders`.

use super::*;

impl RoamPeer {
    /// Answer the pending `session/request_permission` from this peer
    /// (CONTRACT §5; the spine routes `respond_permission` here when the peer
    /// owns the active session).
    pub fn respond_permission(
        &self,
        tool_call_id: &str,
        outcome: PermissionOutcome,
    ) -> Result<(), AcpError> {
        crate::spine::unregister_permission_answer_owned(
            tool_call_id,
            self.label(),
            self.host.owner_id(),
        );
        let cell = self
            .inner
            .lock()
            .pending_permission
            .remove(tool_call_id)
            .ok_or_else(|| AcpError::internal_error().data("no pending roam permission request"))?;
        let responder = cell
            .lock()
            .take()
            .ok_or_else(|| AcpError::internal_error().data("roam permission already answered"))?;
        responder
            .respond(crate::session::permission_response(outcome))
            .map_err(|error| {
                AcpError::internal_error().data(format!("roam permission respond: {error}"))
            })
    }

    /// A `session/request_permission` arrived: stash the responder and prompt
    /// the UI. The host emits only while this peer's session is displayed.
    pub(crate) fn on_permission_request(
        self: &Arc<Self>,
        req: RequestPermissionRequest,
        responder: Responder<RequestPermissionResponse>,
    ) {
        let wire_session = req.session_id.to_string();
        if wire_session.is_empty() {
            let _ = responder.respond_with_error(
                AcpError::internal_error().data("permission request has no session id"),
            );
            return;
        }
        let key = self.host.display_id(&wire_session);
        let owner = self.label().to_string();
        let request = crate::session::permission_request(&req).on_chat(&key, &owner);
        let tool_call_id = request.tool_call_id.clone();
        let cell: crate::spine::ParkedPermission = Arc::new(Mutex::new(Some(responder)));
        let answer_peer = self.clone();
        let answer: crate::spine::PermissionAnswer =
            Arc::new(move |id, outcome| answer_peer.respond_permission(id, outcome));
        let reject: crate::spine::PermissionReject = {
            let cell = cell.clone();
            Arc::new(move |error| {
                if let Some(responder) = cell.lock().take() {
                    let _ = responder.respond_with_error(error);
                }
            })
        };
        // Register before publishing the prompt.  A duplicate id is rejected
        // on its own wire rather than leaving a second responder parked.
        if !crate::spine::register_permission_answer_for(
            tool_call_id.clone(),
            &owner,
            &key,
            answer,
            Some(reject),
            self.host.owner_id(),
        ) {
            return;
        }
        self.inner
            .lock()
            .pending_permission
            .insert(tool_call_id, cell);
        self.host.permission(&key, request);
    }

    /// Server→client requests the UI can answer (recipe params, elicitation).
    /// The same parked-responder seam as the spine: the core exposes
    /// `respond_recipe_params`/`respond_elicitation` regardless of which wire
    /// asked, so declaring the capability on a peer now means it works there.
    pub(crate) fn on_server_request(&self, method: &str, params: &Value, responder: Responder<Value>) {
        // A peer's params carry the peer's RAW session id (never prefixed), so
        // inferring the owner from them labelled every peer form "main". Stamp
        // this connection's real owner — the same one permissions use.
        let owner = crate::SessionOwner {
            kind: "roam".into(),
            label: self.label().to_string(),
        };
        match method {
            "_goose/unstable/session/recipe/request-params" => {
                crate::spine::park_server_request_on(
                    PendingRequest::RecipeParams,
                    method,
                    params,
                    owner,
                    responder,
                    self.host.owner_id(),
                );
            }
            "elicitation/create" => {
                crate::spine::park_server_request_on(
                    PendingRequest::Elicitation,
                    method,
                    params,
                    owner,
                    responder,
                    self.host.owner_id(),
                );
            }
            _ => {
                let _ = responder.respond_with_error(
                    AcpError::method_not_found()
                        .data(format!("not supported by this client: {method}")),
                );
            }
        }
    }

}
