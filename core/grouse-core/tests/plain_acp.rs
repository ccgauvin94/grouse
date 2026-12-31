// SPDX-License-Identifier: AGPL-3.0-or-later

// test_support is shared with spine.rs; this target intentionally uses only a subset.
#![allow(dead_code, unused_macros, unused_imports)]

//! Portable ACP tests against the standard-only fake-server profile.

use std::time::{Duration, Instant};

use grouse_core::{
    ConnectionStatus, ItemKind, PermissionOutcome, Prompt, PromptBlock, RefreshMode, SendExpect,
    TranscriptOp,
};
use serde_json::{json, Value};

mod test_support;
use test_support::*;

fn assert_no_goose_calls(server: &FakeServer) {
    let frames = server.frames.lock();
    let unexpected: Vec<String> = frames
        .iter()
        .filter_map(|frame| {
            let method = frame.get("method")?.as_str()?;
            method.starts_with("_goose/").then(|| method.to_string())
        })
        .collect();
    assert!(
        unexpected.is_empty(),
        "plain ACP endpoint received Goose RPCs: {unexpected:?}"
    );
    assert!(
        !frames.iter().any(|frame| {
            frame.get("method").and_then(Value::as_str) == Some("initialize")
                && frame
                    .pointer("/params/clientCapabilities/_meta/goose")
                    .is_some()
        }),
        "plain ACP initialize carried Goose client metadata"
    );
    assert!(
        !frames.iter().any(|frame| {
            frame.get("method").and_then(Value::as_str) == Some("session/new")
                && frame.pointer("/params/_meta").is_some()
        }),
        "plain ACP session/new carried Goose metadata"
    );
}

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
    assert_no_goose_calls(&server);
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
    let loads = server.frames_for("session/load");
    assert_eq!(loads.len(), 1, "one cold full load: {loads:?}");
    assert!(
        loads[0].pointer("/params/_meta").is_none(),
        "plain cold load must not request a Goose replay tail: {:?}",
        loads[0]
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
    let list_frames = server.frames_for("session/list");
    assert!(!list_frames.is_empty());
    assert!(
        list_frames
            .iter()
            .all(|frame| frame.pointer("/params/_meta").is_none()),
        "plain session/list must not carry Goose metadata: {list_frames:?}"
    );
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].project_id, None);
    assert_eq!(sessions[0].message_count, -1, "unknown plain history is not a fabricated zero");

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
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_without_history_capabilities_degrades_without_rpc() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    server.set_plain_acp_no_history(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain no-history Ready",
    );

    core.list_sessions();
    let ev = wait_for(&ev_rx, |ev| matches!(ev, Ev::Sessions(_)), "empty history");
    let Ev::Sessions(rows) = ev else {
        unreachable!()
    };
    assert!(rows.is_empty());
    assert!(server.frames_for("session/list").is_empty());
    assert!(server.frames_for("session/load").is_empty());
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_without_load_capability_fails_before_wire() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    server.set_plain_acp_no_load(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain no-load Ready",
    );

    core.open_session("sess-e2e".to_string());
    let ev = wait_for(&ev_rx, |ev| matches!(ev, Ev::OpenFailed(..)), "load refusal");
    let Ev::OpenFailed(session_id, message) = ev else {
        unreachable!()
    };
    assert_eq!(session_id, "sess-e2e");
    assert!(message.contains("session/load"), "{message}");
    assert!(server.frames_for("session/load").is_empty());
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_fresh_cache_forces_full_load_without_backfill() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 2;
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain Ready",
    );
    core.list_sessions();
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Sessions(_)),
        "plain list for freshness baseline",
    );
    while ev_rx.try_recv().is_ok() {}

    // The plain list reports messageCount 0, so this cache looks fresh to the
    // Goose freshness planner. Without session/info it must NOT be suppressed.
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[item("cached-1", ItemKind::Agent, "cached row")],
        "messages:0",
        true,
    ));
    core.open_session("sess-e2e".to_string());

    let loads = wait_for_frames(&server, "session/load", 1, "plain fresh-cache load");
    assert!(
        loads[0].pointer("/params/_meta").is_none(),
        "fresh-cache fallback must be a full load, not a tail/suppression: {:?}",
        loads[0]
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain fresh-cache Ready",
    );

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
    assert!(
        !text.contains("cached row"),
        "the full replay replaced the cached paint instead of appending: {text}"
    );
    assert!(
        !core.window().has_older,
        "no replaySkipped means no has_older claim"
    );

    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        server.frames_for("session/load").len(),
        1,
        "a plain full load must not start background backfill"
    );
    // A live turn after the full rebuild must not inherit the old merge gate
    // or duplicate the authoritative rows.
    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "after replay".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "plain post-rebuild turn",
    );
    let texts: Vec<String> = core
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert!(!texts.iter().any(|text| text.contains("cached row")));
    assert_eq!(texts.iter().filter(|text| text.contains("history row 0")).count(), 1);
    assert_eq!(texts.iter().filter(|text| text.contains("history row 1")).count(), 1);
    assert!(texts.iter().any(|text| text.contains("after replay from fake goose")));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_failed_load_preserves_cached_state() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain failed-load Ready",
    );
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[item("cached-stale", ItemKind::Agent, "cached stale row")],
        "messages:2",
        true,
    ));
    core.load_cached_transcript("sess-e2e".to_string());
    server.fail_load.store(true, std::sync::atomic::Ordering::SeqCst);
    core.open_session("sess-e2e".to_string());
    wait_for(&ev_rx, |ev| matches!(ev, Ev::OpenFailed(..)), "failed plain load");
    assert!(core.window().cached, "failed load cleared the cached/stale state");
    assert!(core.transcript().iter().any(|message| message.content.contains("cached stale row")));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_failed_load_restores_an_empty_view_after_partial_replay() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain empty-view Ready",
    );
    assert!(core.transcript().is_empty());

    *server.history.lock() = 2;
    server.fail_load.store(true, std::sync::atomic::Ordering::SeqCst);
    core.open_session("sess-e2e".to_string());
    wait_for(&ev_rx, |ev| matches!(ev, Ev::OpenFailed(..)), "partial failed load");

    assert!(
        core.transcript().is_empty(),
        "partial replay rows must not replace the originally empty view: {:?}",
        core.transcript()
    );
    assert!(
        server.frames_for("session/load").len() == 1,
        "the failed load must have streamed its partial replay"
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_cancelled_load_restores_an_empty_view() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain cancellation Ready",
    );
    assert!(core.transcript().is_empty());

    *server.history.lock() = 2;
    server.gate_load.store(true, std::sync::atomic::Ordering::SeqCst);
    core.open_session("sess-e2e".to_string());
    let deadline = Instant::now() + Duration::from_secs(5);
    while core.transcript().is_empty() {
        assert!(Instant::now() < deadline, "partial replay did not arrive");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Superseding the wire drops the in-flight replay future. Attach-only
    // handshake leaves the displayed store in place, so this observes the
    // guard's rollback rather than a new session's paint.
    core.connect_attach(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "attach after cancelled replay",
    );
    server.release_load.notify_one();

    assert!(
        core.transcript().is_empty(),
        "cancellation must restore the empty view, not partial replay rows: {:?}",
        core.transcript()
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_cancelled_paged_load_restores_full_cache_and_cursor() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "paged cancellation Ready",
    );

    let cached: Vec<grouse_core::Item> = (0..70)
        .map(|n| {
            item(
                &format!("cached-{n}"),
                ItemKind::Agent,
                &format!("cached row {n}"),
            )
        })
        .collect();
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &cached,
        "messages:0",
        true,
    ));
    core.load_cached_transcript("sess-e2e".to_string());
    // The fake's canned replay is the branch that supports gating after its
    // rows; the cached transcript supplies the paged prefix under test.
    server.gate_load.store(true, std::sync::atomic::Ordering::SeqCst);
    core.open_session("sess-e2e".to_string());
    wait_for_frames(&server, "session/load", 1, "paged replay request");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server
        .gate_load_started
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        assert!(Instant::now() < deadline, "gated replay did not start");
        std::thread::sleep(Duration::from_millis(20));
    }

    core.connect_attach(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "attach after paged cancellation",
    );
    server.release_load.notify_one();

    let transcript = core.transcript();
    assert_eq!(transcript.len(), 70, "the older prefix must survive rollback");
    assert!(transcript.iter().all(|message| message.content.starts_with("cached row")));
    assert!(!transcript.iter().any(|message| {
        message.content.contains("history row") || message.content.contains("replayed line")
    }));
    let window = core.window();
    assert_eq!(window.oldest_id, "cached-10");
    assert_eq!(window.newest_id, "cached-69");
    assert!(window.has_older, "the original load_older cursor must survive");
    assert!(window.cached, "the original cached/stale state must survive");
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_incomplete_cache_is_rebuilt_from_the_server() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 2;
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain incomplete-cache Ready",
    );

    // An empty freshness stamp models a turn lost mid-stream. It must never be
    // treated as a current cache or merged with the next authoritative replay.
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[item("partial", ItemKind::Agent, "partial turn")],
        "",
        false,
    ));
    core.open_session("sess-e2e".to_string());
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain incomplete-cache reopen",
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while !core
        .transcript()
        .iter()
        .any(|message| message.content.contains("history row 1"))
    {
        assert!(Instant::now() < deadline, "incomplete cache was not rebuilt");
        std::thread::sleep(Duration::from_millis(50));
    }
    let text: String = core
        .transcript()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert!(!text.contains("partial turn"), "stale partial row survived: {text}");
    assert!(text.contains("history row 0") && text.contains("history row 1"));
    assert!(!core.window().has_older);
    let loads = server.frames_for("session/load");
    assert_eq!(loads.len(), 1);
    assert!(loads[0].pointer("/params/_meta").is_none());
    assert_no_goose_calls(&server);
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
    // Deliver the old turn's chunk only after the newer turn is open. It must
    // update the original row, not create a duplicate at the newest position.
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

    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "second plain turn end",
    );
    let items = core.rich_transcript();
    let texts: Vec<String> = items.iter().map(|item| item.text.clone()).collect();
    assert_eq!(
        texts.iter().filter(|text| text.contains("late")).count(),
        1,
        "late chunk must be delivered exactly once: {texts:?}"
    );
    let late = texts
        .iter()
        .position(|text| text.contains("late"))
        .expect("late chunk missing");
    let second = texts
        .iter()
        .position(|text| text.contains("second from fake goose"))
        .expect("second turn missing");
    assert!(late < second, "late old-turn chunk leaked into the next turn: {texts:?}");
    assert_eq!(
        items.iter().filter(|item| item.message_id == "m-1").count(),
        1,
        "late chunk duplicated the original message id: {items:?}"
    );
    assert!(
        items.iter().any(|item| item.message_id == "m-2"),
        "the second turn must have a distinct message id: {items:?}"
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_partial_goose_probe_failure_disables_enrichment() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_goose_probe_fail(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "partial Goose Ready",
    );

    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "plain still works".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "partial Goose prompt end",
    );

    let goose_frames: Vec<Value> = server
        .frames
        .lock()
        .iter()
        .filter(|frame| {
            frame
                .get("method")
                .and_then(Value::as_str)
                .is_some_and(|method| method.starts_with("_goose/"))
        })
        .cloned()
        .collect();
    assert_eq!(goose_frames.len(), 1, "only the capability probe may reach the server: {goose_frames:?}");
    assert_eq!(
        goose_frames[0].get("method").and_then(Value::as_str),
        Some("_goose/unstable/config/read-all")
    );
    core.disconnect();
}

#[test]
fn plain_acp_identity_change_during_enriched_retry_falls_back_to_standard() {
    let h = spine_harness();
    let (server, port) = h.server();
    // The first initialize/probe is Goose; the enriched retry and every later
    // initialize are a plain ACP endpoint.
    server
        .plain_after_initialize
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "standard fallback Ready",
    );

    let initialize = wait_for_frames(&server, "initialize", 3, "identity-change fallback");
    assert!(initialize[0]
        .pointer("/params/clientCapabilities/_meta/goose")
        .is_none());
    assert!(initialize[1]
        .pointer("/params/clientCapabilities/_meta/goose")
        .is_some());
    assert!(
        initialize[2]
            .pointer("/params/clientCapabilities/_meta/goose")
            .is_none(),
        "a plain response to the enriched retry must trigger standard ACP, not another enriched mode"
    );
    let new_sessions = server.frames_for("session/new");
    assert_eq!(new_sessions.len(), 1);
    assert!(new_sessions[0].pointer("/params/_meta").is_none());

    let frames = server.frames.lock();
    let enriched = frames
        .iter()
        .position(|frame| {
            frame.get("method").and_then(Value::as_str) == Some("initialize")
                && frame
                    .pointer("/params/clientCapabilities/_meta/goose")
                    .is_some()
        })
        .expect("enriched initialize frame");
    assert!(frames[..enriched].iter().any(|frame| {
        frame.get("method").and_then(Value::as_str)
            == Some("_goose/unstable/config/read-all")
    }));
    assert!(
        !frames[enriched..].iter().any(|frame| {
            frame
                .get("method")
                .and_then(Value::as_str)
                .is_some_and(|method| method.starts_with("_goose/"))
        }),
        "no Goose RPC may follow the plain identity response"
    );
    drop(frames);
    core.disconnect();
}

#[test]
fn plain_acp_standard_permission_request_can_be_answered() {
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

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "id": "perm-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "sess-e2e",
            "toolCall": {
                "toolCallId": "tc-perm",
                "title": "Run command",
                "rawInput": {"command": "echo hi"}
            },
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]
        }
    }));
    let ev = wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Permission(_)),
        "plain permission",
    );
    let Ev::Permission(request) = ev else {
        unreachable!()
    };
    assert_eq!(request.tool_call_id, "tc-perm");
    assert_eq!(request.session_id, "sess-e2e");

    core.respond_permission(
        "tc-perm".to_string(),
        PermissionOutcome::Selected {
            option_id: "allow".to_string(),
        },
    );
    let response = wait_for_response(&server, "perm-1");
    assert_eq!(
        response.pointer("/result/outcome/outcome").and_then(Value::as_str),
        Some("selected")
    );
    assert_eq!(
        response.pointer("/result/outcome/optionId").and_then(Value::as_str),
        Some("allow")
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_permission_then_cancel_answers_the_parked_request() {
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

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "id": "perm-cancel-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "sess-e2e",
            "toolCall": {
                "toolCallId": "tc-cancel-perm",
                "title": "Run command",
                "rawInput": {"command": "echo hi"}
            },
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]
        }
    }));
    wait_for(&ev_rx, |ev| matches!(ev, Ev::Permission(_)), "permission before cancel");

    core.cancel();
    let response = wait_for_response(&server, "perm-cancel-1");
    assert_eq!(
        response.pointer("/result/outcome/outcome").and_then(Value::as_str),
        Some("cancelled")
    );
    let cancels = wait_for_frames(&server, "session/cancel", 1, "plain cancellation");
    assert_eq!(
        cancels[0].pointer("/params/sessionId").and_then(Value::as_str),
        Some("sess-e2e")
    );
    core.disconnect();
}

#[test]
fn plain_acp_permission_uses_its_request_session_not_the_bound_session() {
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

    // The bound chat is sess-e2e.  This request belongs to a background chat;
    // attributing it to the bound chat would put the approval on the wrong row.
    server.push_notification(json!({
        "jsonrpc": "2.0",
        "id": "perm-background-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "sess-background",
            "toolCall": {
                "toolCallId": "tc-background-perm",
                "title": "Run background command",
                "rawInput": {"command": "echo background"}
            },
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]
        }
    }));
    let ev = wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Permission(_)),
        "background permission",
    );
    let Ev::Permission(request) = ev else {
        unreachable!()
    };
    assert_eq!(request.session_id, "sess-background");
    assert_eq!(request.owner, "main");

    core.respond_permission(
        "tc-background-perm".to_string(),
        PermissionOutcome::Cancelled,
    );
    let response = wait_for_response(&server, "perm-background-1");
    assert_eq!(
        response.pointer("/result/outcome/outcome").and_then(Value::as_str),
        Some("cancelled")
    );
    core.disconnect();
}

#[test]
fn plain_acp_standard_cancel_notification() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    server
        .hold_prompts
        .store(true, std::sync::atomic::Ordering::SeqCst);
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
                text: "hold".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    wait_for_frames(&server, "session/prompt", 1, "held plain prompt");
    core.cancel();
    let cancels = wait_for_frames(&server, "session/cancel", 1, "plain cancellation");
    assert_eq!(
        cancels[0]
            .pointer("/params/sessionId")
            .and_then(Value::as_str),
        Some("sess-e2e")
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_ignores_goose_lookalike_metadata() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.extra_list_rows.lock() = vec![json!({
        "sessionId": "vendor-session",
        "title": "Vendor chat",
        "updatedAt": "2026-08-12T01:00:00.000Z",
        "cwd": "/tmp",
        "_meta": {
            "projectId": "assistant",
            "archivedAt": "2026-08-12T02:00:00.000Z",
            "messageCount": 99,
            "lastMessageAt": "2026-08-12T03:00:00.000Z",
            "lastMessageSnippet": "not a Goose field",
            "vendor": {"preserved": true}
        }
    })];
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain Ready",
    );
    core.list_sessions();
    let sessions = wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Sessions(rows) if rows.iter().any(|row| row.id == "vendor-session")),
        "plain vendor row",
    );
    let Ev::Sessions(sessions) = sessions else {
        unreachable!()
    };
    let row = sessions
        .iter()
        .find(|row| row.id == "vendor-session")
        .unwrap();
    assert_eq!(row.project_id, None);
    assert_eq!(row.message_count, -1);
    assert_eq!(row.updated_at, "2026-08-12T01:00:00.000Z");
    assert_eq!(row.last_message_snippet, None);
    assert!(!row.archived);
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_failed_full_refresh_restores_memory_and_disk_cache() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 1;
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "full Ready",
    );

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "sess-e2e",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "in-memory row"},
                "messageId": "live-1"
            }
        }
    }));
    std::thread::sleep(Duration::from_millis(150));
    let disk = item("disk-cache", ItemKind::Agent, "disk cache row");
    assert!(h
        .cache_store()
        .save_transcript("sess-e2e", &[disk], "messages:0", true));
    server
        .fail_load
        .store(true, std::sync::atomic::Ordering::SeqCst);
    core.refresh_session("sess-e2e".to_string(), RefreshMode::Full);
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::OpenFailed(..)),
        "failed full refresh",
    );

    let texts: Vec<String> = core
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("in-memory row")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("disk cache row")),
        "{texts:?}"
    );
    let saved = h
        .cache_store()
        .load_transcript("sess-e2e")
        .expect("full refresh must not delete the old cache");
    assert!(saved
        .0
        .iter()
        .any(|item| item.text.contains("disk cache row")));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_empty_replay_stays_stale_and_retries_full_load() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 1;
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "empty Ready",
    );

    let stale = item("stale-cache", ItemKind::Agent, "stale cache row");
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[stale],
        "2026-08-12T00:00:00.000Z",
        true,
    ));
    core.load_cached_transcript("sess-e2e".to_string());
    while ev_rx.try_recv().is_ok() {}
    server
        .empty_load
        .store(true, std::sync::atomic::Ordering::SeqCst);
    core.refresh_session("sess-e2e".to_string(), RefreshMode::Quick);
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "empty replay Ready",
    );

    assert!(core
        .rich_transcript()
        .iter()
        .any(|item| item.text.contains("stale cache row")));
    assert!(
        core.window().cached,
        "ambiguous empty replay certified stale paint"
    );
    let stamp = h
        .cache_store()
        .load_transcript("sess-e2e")
        .map(|(_, stamp, _)| stamp);
    assert_eq!(
        stamp.as_deref(),
        Some(""),
        "empty replay saved a freshness token"
    );

    while ev_rx.try_recv().is_ok() {}
    core.open_session("sess-e2e".to_string());
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "retry Ready",
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !core
        .rich_transcript()
        .iter()
        .any(|item| item.text.contains("history row 0"))
    {
        assert!(
            Instant::now() < deadline,
            "full retry did not replace stale paint"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!core
        .rich_transcript()
        .iter()
        .any(|item| item.text.contains("stale cache row")));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_does_not_render_goose_lookalike_tool_metadata() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain tool Ready",
    );

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "sess-e2e",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "vendor-tool",
                "title": "Vendor tool",
                "rawInput": {"query": "plain"},
                "_meta": {"goose": {"mcpApp": {
                    "resourceUri": "ui://vendor/app",
                    "extensionName": "vendor"
                }}}
            }
        }
    }));
    let event = wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Item(TranscriptOp::Upsert { item }) if item.id == "vendor-tool"),
        "plain vendor tool",
    );
    let Ev::Item(TranscriptOp::Upsert { item }) = event else {
        unreachable!()
    };
    assert_ne!(item.kind, ItemKind::McpApp);
    assert_eq!(item.app_key, "");
    assert_no_goose_calls(&server);
    core.disconnect();
}


#[test]
fn plain_acp_core_elicitation_can_be_answered_without_unstable_shim() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(&ev_rx, |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)), "plain Ready");

    server.push_notification(json!({
        "jsonrpc": "2.0",
        "id": "elicit-plain-1",
        "method": "elicitation/create",
        "params": {
            "sessionId": "sess-e2e",
            "requestedSchema": {"type": "object", "properties": {"answer": {"type": "string"}}}
        }
    }));
    let ev = wait_for(&ev_rx, |ev| matches!(ev, Ev::Elicitation(_)), "plain elicitation");
    let Ev::Elicitation(request) = ev else { unreachable!() };
    assert!(request.request_id.starts_with("main:elicit:"));
    assert_eq!(request.session_id, "sess-e2e");
    assert_eq!(request.owner.kind, "main");
    assert!(request.schema.contains("answer"));

    core.respond_elicitation(request.request_id, "accept".into(), r#"{"answer":"yes"}"#.into());
    let response = wait_for_response(&server, "elicit-plain-1");
    assert_eq!(response.pointer("/result/action").and_then(Value::as_str), Some("accept"));
    assert_eq!(response.pointer("/result/content/answer").and_then(Value::as_str), Some("yes"));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_bound_session_reconnect_rebuilds_without_duplicate_or_stale_rows() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    *server.history.lock() = 2;
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[item("cached-stale", ItemKind::Agent, "cached stale row")],
        "2026-01-01T00:00:00.000Z",
        true,
    ));
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect_resume(server_config(port), "sess-e2e".to_string());
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "initial plain bound Ready",
    );
    assert_eq!(core.active_session_id().as_deref(), Some("sess-e2e"));
    assert_eq!(server.frames_for("initialize").len(), 1);
    assert_eq!(server.frames_for("session/load").len(), 1);
    while ev_rx.try_recv().is_ok() {}

    server.drop_connections();
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Error { .. })),
        "plain bound drop observed",
    );
    wait_for_frames(&server, "initialize", 2, "plain bound reconnect");
    let loads = wait_for_frames(&server, "session/load", 2, "authoritative plain reload");
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "reconnected plain bound Ready",
    );

    assert_eq!(core.active_session_id().as_deref(), Some("sess-e2e"));
    assert_eq!(loads.len(), 2);
    for load in loads {
        assert_eq!(
            load.pointer("/params/sessionId").and_then(Value::as_str),
            Some("sess-e2e")
        );
        assert!(
            load.pointer("/params/_meta").is_none(),
            "plain reconnect load must be a full standard ACP load: {load:?}"
        );
    }
    let rows: Vec<String> = core
        .transcript()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(
        rows,
        vec!["history row 0".to_string(), "history row 1".to_string()],
        "the authoritative replay must replace, not append to, the live/cache rows: {rows:?}"
    );
    assert!(!rows.iter().any(|row| row.contains("cached stale row")));
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_attach_reconnect_restores_wire_without_binding() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect_attach(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "initial plain attach Ready",
    );
    assert!(core.connected());
    assert!(!core.ready());
    assert_eq!(core.active_session_id(), None);
    assert!(server.frames_for("session/load").is_empty());
    assert!(server.frames_for("session/new").is_empty());
    while ev_rx.try_recv().is_ok() {}

    server.drop_connections();
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Error { .. })),
        "plain attach drop observed",
    );
    wait_for_frames(&server, "initialize", 2, "plain attach reconnect");
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "reconnected plain attach Ready",
    );

    assert!(core.connected());
    assert!(!core.ready());
    assert_eq!(
        core.active_session_id(),
        None,
        "an attach reconnect must not bind or display a session"
    );
    assert!(server.frames_for("session/load").is_empty());
    assert!(server.frames_for("session/new").is_empty());
    assert_no_goose_calls(&server);
    core.disconnect();
}

#[test]
fn plain_acp_prompt_queued_during_reconnect_flushes_to_same_session() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);

    core.connect_resume(server_config(port), "sess-e2e".to_string());
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "initial plain resume Ready",
    );
    assert_eq!(core.active_session_id().as_deref(), Some("sess-e2e"));
    let new_sessions = server.frames_for("session/new").len();
    while ev_rx.try_recv().is_ok() {}

    server.drop_connections();
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Error { .. })),
        "plain resume drop observed",
    );
    core.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: "typed while plain ACP reconnects".to_string(),
            }],
        },
        Some(SendExpect {
            session_id: "sess-e2e".to_string(),
        }),
    );
    assert!(
        server.frames_for("session/prompt").is_empty(),
        "the queued prompt must not be written to the dead socket"
    );

    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain reconnect Ready flushes pending prompt",
    );
    let prompts = wait_for_frames(&server, "session/prompt", 1, "queued plain prompt");
    assert_eq!(
        prompts[0]
            .pointer("/params/sessionId")
            .and_then(Value::as_str),
        Some("sess-e2e")
    );
    assert_eq!(
        prompts[0]
            .pointer("/params/prompt/0/text")
            .and_then(Value::as_str),
        Some("typed while plain ACP reconnects")
    );
    assert!(core.ready());
    assert_eq!(core.active_session_id().as_deref(), Some("sess-e2e"));
    assert_eq!(
        server.frames_for("session/new").len(),
        new_sessions,
        "reconnect must resume the bound session, not create a substitute"
    );
    assert_no_goose_calls(&server);
    core.disconnect();
}
