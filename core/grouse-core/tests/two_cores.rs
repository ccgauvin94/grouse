// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two independent Core instances sharing one scripted server.

// test_support is shared with spine.rs; this target uses a subset.
#![allow(dead_code, unused_macros, unused_imports)]

use std::time::{Duration, Instant};

use grouse_core::{ConnectionStatus, Core};
use serde_json::{json, Value};

mod test_support;
use test_support::*;

#[test]
fn two_cores_keep_independent_sessions_and_revalidate_server_state() {
    let h = spine_harness();
    let (server, port) = h.server();
    let (tx_a, rx_a) = h.listener();
    let core_a = h.core(tx_a);
    let (tx_b, rx_b) = std::sync::mpsc::channel();
    let cache_b = h.cache_dir().join("client-b");
    let core_b = Core::new(
        Box::new(RecordingListener::new(tx_b)),
        cache_b.to_string_lossy().into_owned(),
    );

    core_a.connect(server_config(port));
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core A Ready",
    );
    core_b.connect(server_config(port));
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core B Ready",
    );

    *server.extra_list_rows.lock() = ["sess-a", "sess-b"]
        .iter()
        .map(|id| {
            json!({
                "sessionId": id,
                "title": id,
                "updatedAt": "2026-08-12T00:00:00Z",
                "cwd": "/tmp",
                "_meta": {"messageCount": 3}
            })
        })
        .collect();
    core_a.list_sessions();
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Sessions(rows) if rows.len() == 3),
        "shared session list",
    );

    core_a.open_session("sess-a".to_string());
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core A session Ready",
    );
    let cache = h.cache_store();
    let deadline = Instant::now() + Duration::from_secs(5);
    while cache.load_transcript("sess-a").map(|(_, stamp, _)| stamp)
        != Some("messages:3".to_string())
    {
        assert!(Instant::now() < deadline, "core A cache was not stamped");
        std::thread::sleep(Duration::from_millis(50));
    }

    core_b.open_session("sess-b".to_string());
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core B session Ready",
    );
    assert_eq!(core_b.active_session_id().as_deref(), Some("sess-b"));

    // Another client writes: the server count moves, so A must verify rather
    // than trusting its fresh-looking cache. B's active session is unrelated.
    *server.info_count.lock() = 4;
    let before = server.frames_for("session/load").len();
    core_a.open_session("sess-a".to_string());
    let deadline = Instant::now() + Duration::from_secs(5);
    let load = loop {
        let frames = server.frames_for("session/load");
        if frames.len() > before {
            break frames.last().unwrap().clone();
        }
        assert!(
            Instant::now() < deadline,
            "core A did not reload after the server write"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        load.pointer("/params/_meta/replayTail")
            .and_then(Value::as_u64),
        Some(100),
        "server freshness must force a bounded catch-up: {load:?}"
    );
    assert_eq!(core_b.active_session_id().as_deref(), Some("sess-b"));

    core_a.disconnect();
    core_b.disconnect();
}
