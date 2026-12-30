// SPDX-License-Identifier: AGPL-3.0-or-later

#![allow(dead_code, unused_macros, unused_imports)]

//! Server-request listener ownership: the portable Core fallback must not
//! compete with the explicit GrouseUnstable listener for the same owner.

use std::time::{Duration, Instant};

use grouse_core::ConnectionStatus;
use serde_json::{json, Value};

mod test_support;
use test_support::*;

fn wait_for_response(server: &FakeServer, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let found = server
            .frames
            .lock()
            .iter()
            .find(|frame| {
                frame.get("method").is_none() && frame.get("id").and_then(Value::as_str) == Some(id)
            })
            .cloned();
        if let Some(frame) = found {
            return frame;
        }
        assert!(
            Instant::now() < deadline,
            "no response for server request {id}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn core_fallback_does_not_duplicate_unstable_elicitation() {
    let h = spine_harness();
    let (server, port) = h.server();
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    let (unstable, uev_rx) = h.unstable();
    unstable.set_owner(core.clone());

    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "listener Ready",
    );
    while ev_rx.try_recv().is_ok() {}
    while uev_rx.try_recv().is_ok() {}

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "id": "elicit-shared-1",
        "method": "elicitation/create",
        "params": {
            "sessionId": "sess-e2e",
            "requestedSchema": {"type": "object", "properties": {"answer": {"type": "string"}}}
        }
    }));

    let event = wait_for_unstable(
        &uev_rx,
        |ev| matches!(ev, UEv::Elicitation(..)),
        "unstable elicitation",
    );
    let UEv::Elicitation(owner, request_id, schema, session_id) = event else {
        unreachable!()
    };
    assert_eq!(owner.kind, "main");
    assert_eq!(session_id, "sess-e2e");
    assert!(schema.contains("answer"));

    // Both callbacks run on the core runtime. Give a duplicate fallback callback
    // a chance to arrive before asserting that only the explicit listener fired.
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        !ev_rx.try_iter().any(|ev| matches!(ev, Ev::Elicitation(_))),
        "Core fallback and GrouseUnstable both delivered one elicitation"
    );

    unstable.respond_elicitation(
        request_id,
        "accept".to_string(),
        r#"{"answer":"yes"}"#.to_string(),
    );
    let response = wait_for_response(&server, "elicit-shared-1");
    assert_eq!(
        response.pointer("/result/action").and_then(Value::as_str),
        Some("accept")
    );
    assert_eq!(
        response
            .pointer("/result/content/answer")
            .and_then(Value::as_str),
        Some("yes")
    );
    core.disconnect();
}
