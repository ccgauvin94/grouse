// SPDX-License-Identifier: AGPL-3.0-or-later

use std::collections::VecDeque;
use std::sync::Arc;

use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::session::ChatEndpoint;
use crate::spine::AcpError;
use crate::Core;

struct FakeEndpoint {
    label: Option<String>,
    replies: Mutex<VecDeque<Result<Value, String>>>,
    requests: Mutex<Vec<Value>>,
}

impl FakeEndpoint {
    fn new(label: Option<&str>, replies: Vec<Result<Value, String>>) -> Arc<Self> {
        Arc::new(Self {
            label: label.map(str::to_string),
            replies: Mutex::new(replies.into()),
            requests: Mutex::new(Vec::new()),
        })
    }
}

impl ChatEndpoint for FakeEndpoint {
    fn request(&self, _method: &str, params: Value) -> BoxFuture<'static, Result<Value, AcpError>> {
        self.requests.lock().push(params);
        let reply = self.replies.lock().pop_front().expect("scripted reply");
        Box::pin(async move { reply.map_err(|message| AcpError::internal_error().data(message)) })
    }

    fn notify(&self, _method: &str, _params: Value) -> Result<(), AcpError> {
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
}

fn ok() -> Value {
    json!({"content": [], "isError": false})
}

fn core() -> Arc<Core> {
    let dir = std::env::temp_dir().join(format!(
        "grouse-tools-contract-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id(),
    ));
    Core::new(
        Box::new(crate::session::hub::NullListener),
        dir.to_string_lossy().to_string(),
    )
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn legacy_state_params() -> Value {
    json!({
        "sessionId": "hidden",
        "extensionName": "Assistant State",
        "name": "assistantstate__state_items",
        "arguments": {"state": "open", "limit": 5}
    })
}

#[test]
fn canonical_is_first_and_legacy_fallback_rewrites_both_fields() {
    let core = core();
    let endpoint = FakeEndpoint::new(None, vec![Err("tool not found".into()), Ok(ok()), Ok(ok())]);
    run(core.call_grouse_tool(endpoint.as_ref(), legacy_state_params())).unwrap();
    {
        let requests = endpoint.requests.lock();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["extensionName"], "grouse-tools");
        assert_eq!(requests[0]["name"], "grouse-tools__state_items");
        assert_eq!(requests[1]["extensionName"], "Assistant State");
        assert_eq!(requests[1]["name"], "assistantstate__state_items");
        assert_eq!(requests[0]["arguments"], requests[1]["arguments"]);
    }

    // The next call pays no discovery round trip and uses the remembered legacy PAIR.
    run(core.call_grouse_tool(endpoint.as_ref(), crate::tasks::open_params("hidden", 5))).unwrap();
    let requests = endpoint.requests.lock();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["extensionName"], "Assistant State");
    assert_eq!(requests[2]["name"], "assistantstate__state_items");
}

#[test]
fn an_mcp_unknown_error_is_retried_but_not_cached_as_success() {
    let core = core();
    let unknown = json!({"content": [{"type": "text", "text": "unknown tool x"}],
                         "isError": true});
    let endpoint = FakeEndpoint::new(None, vec![Ok(unknown), Ok(ok()), Ok(ok())]);
    run(core.call_grouse_tool(endpoint.as_ref(), legacy_state_params())).unwrap();
    run(core.call_grouse_tool(endpoint.as_ref(), crate::tasks::open_params("hidden", 5))).unwrap();
    let requests = endpoint.requests.lock();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["name"], "grouse-tools__state_items");
    assert_eq!(requests[1]["name"], "assistantstate__state_items");
    assert_eq!(requests[2]["name"], "assistantstate__state_items");
}

#[test]
fn a_real_error_is_never_retried() {
    let core = core();
    let endpoint = FakeEndpoint::new(None, vec![Err("permission denied".into())]);
    let error = run(core.call_grouse_tool(endpoint.as_ref(), legacy_state_params())).unwrap_err();
    assert!(error.to_string().contains("permission denied"));
    assert_eq!(endpoint.requests.lock().len(), 1);
}

#[test]
fn versioned_prepared_send_has_no_legacy_fallback() {
    let core = core();
    let endpoint = FakeEndpoint::new(None, vec![Err("unknown tool".into())]);
    let params = crate::tasks::prepared_send_params("hidden", "i", "h", "a@example.org", "");
    run(core.call_grouse_tool(endpoint.as_ref(), params)).unwrap_err();
    let requests = endpoint.requests.lock();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["name"], "grouse-tools__state_prepared_send");
}

#[test]
fn a_legacy_cache_on_main_does_not_leak_into_a_roam_peer() {
    let core = core();
    let main = FakeEndpoint::new(None, vec![Err("unknown tool".into()), Ok(ok())]);
    run(core.call_grouse_tool(main.as_ref(), legacy_state_params())).unwrap();
    assert_eq!(
        main.requests.lock()[1]["name"],
        "assistantstate__state_items"
    );

    let peer = FakeEndpoint::new(Some("pyrois"), vec![Ok(ok())]);
    run(core.call_grouse_tool(peer.as_ref(), legacy_state_params())).unwrap();
    let requests = peer.requests.lock();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["extensionName"], "grouse-tools");
    assert_eq!(requests[0]["name"], "grouse-tools__state_items");
}

#[test]
fn the_settings_gate_refuses_the_call_before_any_wire_work() {
    let core = core();
    core.set_grouse_tools(false);
    let endpoint = FakeEndpoint::new(None, vec![]);
    let error = run(core.call_grouse_tool(endpoint.as_ref(), legacy_state_params())).unwrap_err();
    assert!(error.to_string().contains("disabled"));
    assert!(endpoint.requests.lock().is_empty());
}
