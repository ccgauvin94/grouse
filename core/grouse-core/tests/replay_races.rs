// SPDX-License-Identifier: AGPL-3.0-or-later

#![allow(dead_code, unused_macros, unused_imports)]

//! Replay races that must be caught up with a bounded tail, not a full reload.

use std::time::{Duration, Instant};

use grouse_core::{ConnectionStatus, ItemKind};
use serde_json::Value;

mod test_support;
use test_support::*;

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !predicate() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn loads_for(server: &FakeServer, session: &str) -> Vec<Value> {
    server
        .frames_for("session/load")
        .into_iter()
        .filter(|frame| {
            frame.pointer("/params/sessionId").and_then(Value::as_str) == Some(session)
        })
        .collect()
}

#[test]
fn a_write_during_suppressed_load_is_caught_up_with_a_bounded_merge() {
    let h = spine_harness();
    let (server, port) = h.server();
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "connect Ready",
    );

    *server.info_count.lock() = 1;
    *server.history.lock() = 1;
    core.list_sessions();
    wait_for(&ev_rx, |ev| matches!(ev, Ev::Sessions(_)), "listed baseline");
    assert!(h.cache_store().save_transcript(
        "sess-e2e",
        &[item("cached-old", ItemKind::Agent, "cached old")],
        "messages:1",
        true,
    ));
    while ev_rx.try_recv().is_ok() {}

    // The first load is suppressed. This write lands during that load, so the
    // post-load probe must downgrade it to a 100-message merge.
    *server.info_count_on_load.lock() = Some(2);
    core.open_session("sess-e2e".to_string());
    wait_until(
        || {
            core.rich_transcript()
                .iter()
                .any(|item| item.text == "history row 1")
        },
        "the concurrent write to appear",
    );

    let loads = loads_for(&server, "sess-e2e");
    assert_eq!(loads.len(), 2, "suppressed load plus one merge: {loads:?}");
    assert_eq!(
        loads[0].pointer("/params/_meta/replayTail").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        loads[1].pointer("/params/_meta/replayTail").and_then(Value::as_u64),
        Some(100),
        "the retry must be a bounded merge, not a full reload: {loads:?}"
    );
    assert!(
        loads.iter().all(|load| load.pointer("/params/_meta/replayTail").is_some()),
        "the concurrent-write path must not request the whole transcript: {loads:?}"
    );
    core.disconnect();
}

#[test]
fn reopen_during_an_active_replay_is_queued_and_runs_after_it() {
    let h = spine_harness();
    let (server, port) = h.server();
    let (ev_tx, ev_rx) = h.listener();
    let core = h.core(ev_tx);
    *server.history.lock() = 0;
    *server.info_count.lock() = 1;
    core.connect(server_config(port));
    wait_for(
        &ev_rx,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "connect Ready",
    );
    core.list_sessions();
    wait_for(&ev_rx, |ev| matches!(ev, Ev::Sessions(_)), "listed baseline");
    while ev_rx.try_recv().is_ok() {}

    server.gate_load.store(true, std::sync::atomic::Ordering::SeqCst);
    core.open_session("sess-e2e".to_string());
    wait_until(
        || server.gate_load_started.load(std::sync::atomic::Ordering::SeqCst),
        "the first replay to be held",
    );
    let before = loads_for(&server, "sess-e2e").len();
    core.open_session("sess-e2e".to_string());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        loads_for(&server, "sess-e2e").len(),
        before,
        "the second open must wait for the active replay"
    );

    server.gate_load.store(false, std::sync::atomic::Ordering::SeqCst);
    server.release_load.notify_one();
    wait_until(
        || loads_for(&server, "sess-e2e").len() >= 2,
        "the queued reopen to run",
    );
    wait_until(
        || {
            core.rich_transcript()
                .iter()
                .any(|item| item.text.contains("replayed line one"))
        },
        "the reopened transcript",
    );
    assert!(
        loads_for(&server, "sess-e2e")
            .iter()
            .all(|load| load.pointer("/params/_meta/replayTail").is_some()),
        "the queued reopen must remain bounded: {:?}",
        loads_for(&server, "sess-e2e")
    );
    core.disconnect();
}
