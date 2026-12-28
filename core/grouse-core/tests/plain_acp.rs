// SPDX-License-Identifier: AGPL-3.0-or-later

// test_support is shared with spine.rs; this target intentionally uses only a subset.
#![allow(dead_code, unused_macros, unused_imports)]

//! Portable ACP tests against the standard-only fake-server profile.

use std::time::{Duration, Instant};

use grouse_core::{ConnectionStatus, Prompt, PromptBlock, SendExpect, TranscriptOp};
use serde_json::json;

mod test_support;
use test_support::*;

#[test]
fn plain_acp_connect_prompt_stream_only() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain Ready",
    );
    assert_eq!(core.active_session_id().as_deref(), Some("sess-e2e"));

    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "hello".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Item(TranscriptOp::Upsert { item }) if item.id == "m-1"),
        "plain agent item",
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, reason) if reason == "end_turn"),
        "plain RunEnded",
    );
    assert!(core.ready());
    core.disconnect();
}

#[test]
fn plain_acp_minimal_list_and_cold_load() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 2;
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect_resume(server_config(port), "sess-e2e".to_string());
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain cold Ready",
    );
    core.list_sessions();
    let sessions = wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Sessions(_)),
        "plain session list",
    );
    let Ev::Sessions(sessions) = sessions else {
        unreachable!()
    };
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].project_id, None);
    assert_eq!(sessions[0].message_count, 0);

    let deadline = Instant::now() + Duration::from_secs(5);
    while !core
        .transcript()
        .iter()
        .any(|message| message.content.contains("history row 1"))
    {
        assert!(
            Instant::now() < deadline,
            "plain full replay did not arrive"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let text: String = core
        .transcript()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert!(text.contains("history row 0"));
    assert!(text.contains("history row 1"));
    core.disconnect();
}

#[test]
fn plain_acp_late_chunk_does_not_corrupt_the_next_turn() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain Ready",
    );

    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "first".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "first plain turn end",
    );

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "sess-e2e",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": " late"},
                "messageId": "m-1"
            }
        }
    }));
    std::thread::sleep(Duration::from_millis(200));

    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "second".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for_frames(&server, "session/prompt", 2, "second plain prompt");
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "second plain turn end",
    );
    let text: String = core
        .transcript()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert!(
        text.contains("late"),
        "late chunk was not silently lost: {text}"
    );
    core.disconnect();
}
