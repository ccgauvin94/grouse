// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two independent Core instances sharing one scripted server.
//!
//! The regression this target guards: two clients with SEPARATE caches observe
//! the SAME session. Client B's write moves the server's copy; the server
//! notifies client A (a remote `session_info_update` pushed to A's connection
//! only); A revalidates through the normal resync pipeline (debounce → probe →
//! bounded-tail merge) and catches up WITHOUT duplicates or ghost rows — and
//! B's own view of the session is untouched by A's catch-up.

// test_support is shared with spine.rs; this target uses a subset.
#![allow(dead_code, unused_macros, unused_imports)]

use std::time::{Duration, Instant};

use grouse_core::{ConnectionStatus, Core};
use serde_json::{json, Value};

mod test_support;
use test_support::*;

/// Both cores connect with DIFFERENT `_meta.client` ids so the fake server can
/// route a pushed notification to ONE of them.
fn config_for(port: u16, client_id: &str) -> grouse_core::ServerConfig {
    let mut config = server_config(port);
    config.client_id = client_id.to_string();
    config
}

#[test]
fn same_session_two_clients_catch_up_without_duplicates() {
    let h = spine_harness();
    let (server, port) = h.server();

    // A synthetic conversation of 3 messages on the server. `history` is what
    // `session/load` replays (honouring `_meta.replayTail`); `info_count` is
    // what the freshness probe reports — the cache-freshness token's source.
    *server.history.lock() = 3;
    *server.info_count.lock() = 3;
    server.set_persist_prompts(true);
    *server.extra_list_rows.lock() = vec![
        json!({
            "sessionId": "sess-shared",
            "title": "Shared chat",
            "updatedAt": "2026-08-12T00:00:00Z",
            "cwd": "/tmp",
            "_meta": {"messageCount": 3}
        }),
        json!({
            "sessionId": "sess-other",
            "title": "B's unrelated chat",
            "updatedAt": "2026-08-12T00:00:00Z",
            "cwd": "/tmp",
            "_meta": {"messageCount": 1}
        }),
    ];

    // Core A and Core B: independent instances, independent caches, different
    // client ids.
    let (tx_a, rx_a) = h.listener();
    let cache_a = h.cache_dir().join("client-a");
    let core_a = Core::new(
        Box::new(RecordingListener::new(tx_a)),
        cache_a.to_string_lossy().into_owned(),
    );
    let (tx_b, rx_b) = h.listener();
    let cache_b = h.cache_dir().join("client-b");
    let core_b = Core::new(
        Box::new(RecordingListener::new(tx_b)),
        cache_b.to_string_lossy().into_owned(),
    );

    core_a.connect(config_for(port, "client-a"));
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core A Ready",
    );
    core_b.connect(config_for(port, "client-b"));
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core B Ready",
    );

    // The normal list-first path supplies the message-count freshness baseline
    // that a later open uses to stamp its cache.
    core_a.list_sessions();
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Sessions(rows) if rows.iter().any(|row| row.id == "sess-shared")),
        "core A session list",
    );
    core_b.list_sessions();
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Sessions(rows) if rows.iter().any(|row| row.id == "sess-shared")),
        "core B session list",
    );

    // Both clients open the SAME session.
    core_a.open_session("sess-shared".to_string());
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core A session Ready",
    );
    core_b.open_session("sess-shared".to_string());
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core B session Ready",
    );

    // Both caches are stamped with the server's message count.
    let cache_a_store = grouse_core::cache::CacheStore::new_for_inspection(cache_a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while cache_a_store.load_transcript("sess-shared").map(|(_, s, _)| s)
        != Some("messages:3".to_string())
    {
        assert!(
            Instant::now() < deadline,
            "core A cache was not stamped messages:3: cache={:?} loads={:?}",
            cache_a_store.load_transcript("sess-shared"),
            server.frames_for("session/load")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let initial_a: Vec<String> = core_a
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert_eq!(
        initial_a.len(),
        3,
        "core A initially holds the 3 history rows: {initial_a:?}"
    );

    // Client B performs a server-owned write: a prompt on the shared session.
    // The fake server streams the live reply to B only (goose never echoes a
    // client's own write back to that client).
    core_b.send_prompt(
        grouse_core::Prompt {
            blocks: vec![grouse_core::PromptBlock::Text {
                text: "hello from B".to_string(),
            }],
        },
        Some(grouse_core::SendExpect {
            session_id: "sess-shared".to_string(),
        }),
    );
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::RunEnded(_, _)),
        "core B RunEnded",
    );

    // The server broadcasts a remote `session_info_update` to client A ONLY.
    // B (the writer) does not receive its own write echoed back.
    server.push_notification_to(
        "client-a",
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-shared",
                "update": {
                    "sessionUpdate": "session_info_update",
                    "title": "Shared chat (remote write)",
                    "updatedAt": "2026-08-12T16:00:00.000Z"
                }
            }
        }),
    );

    // A acknowledges the touch, then the 1.5s debounce fires and the probe
    // reports the moved message count (5 ≠ the 3 A last saw).
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Touched(id, _, _) if id == "sess-shared"),
        "core A session touch",
    );
    // The resync announces Syncing, then Ready when the bounded-tail merge
    // has landed. Waiting for Syncing first pins the Ready we await to the
    // RESYNC, not the open's earlier Ready.
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Syncing)),
        "core A resync Syncing",
    );
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "core A resync Ready",
    );

    // A caught up: the two new rows are present, and NOTHING is duplicated.
    // The merge anchors onto the rows already on screen and appends only the
    // tail the server re-supplied; a duplicate would show up as a repeated
    // "history row N" text or as a 6th/7th item.
    let final_a: Vec<String> = core_a
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert_eq!(
        final_a.len(),
        5,
        "core A holds exactly the 5 server rows after catch-up, no duplicates: {final_a:?}"
    );
    let mut seen = std::collections::HashSet::new();
    for text in &final_a {
        assert!(
            seen.insert(text.clone()),
            "duplicate row in core A transcript: {text:?}\n{final_a:?}"
        );
    }
    assert!(
        final_a.iter().any(|t| t.contains("history row 3")),
        "core A caught up to the first new row: {final_a:?}"
    );
    assert!(
        final_a.iter().any(|t| t.contains("history row 4")),
        "core A caught up to the second new row: {final_a:?}"
    );

    // Cache freshness after the push-driven resync itself: A's on-disk cache
    // must be re-stamped with the server's CURRENT count without requiring an
    // explicit reload from the test.
    let deadline = Instant::now() + Duration::from_secs(5);
    while cache_a_store.load_transcript("sess-shared").map(|(_, s, _)| s)
        != Some("messages:5".to_string())
    {
        assert!(
            Instant::now() < deadline,
            "core A cache was not re-stamped messages:5 after catch-up: cache={:?}",
            cache_a_store.load_transcript("sess-shared")
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // B's own view is untouched by A's catch-up: B is still on the shared
    // session, its active id is unchanged, and its live transcript still holds
    // exactly what B streamed (the 3 history rows plus B's own live reply —
    // A's resync must not have rewritten B's store).
    assert_eq!(
        core_b.active_session_id().as_deref(),
        Some("sess-shared"),
        "B remains on the shared session"
    );
    let final_b: Vec<String> = core_b
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert!(
        final_b.iter().any(|t| t.contains("hello from B from fake goose")),
        "B still holds its own live reply: {final_b:?}"
    );
    // B never received the pushed notification (per-connection routing), so
    // B did NOT resync and did NOT pick up the synthetic history rows 3/4.
    assert!(
        !final_b.iter().any(|t| t.contains("history row 3")),
        "B must not catch up from A's notification: {final_b:?}"
    );

    // B's unrelated session in the list remains untouched: the shared-session
    // churn did not disturb the session list B can see.
    core_b.list_sessions();
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Sessions(rows) if !rows.is_empty()),
        "core B session list",
    );

    core_a.disconnect();
    core_b.disconnect();
}

#[test]
fn plain_two_clients_catch_up_on_notification_without_goose_probes() {
    let h = spine_harness();
    let (server, port) = h.server();
    server.set_plain_acp(true);
    server.set_persist_prompts(true);
    *server.history.lock() = 1;
    *server.info_count.lock() = 1;
    *server.extra_list_rows.lock() = vec![
        json!({
            "sessionId": "sess-shared",
            "title": "Shared plain chat",
            "updatedAt": "2026-08-12T00:00:00Z",
            "cwd": "/tmp"
        }),
        json!({
            "sessionId": "sess-other",
            "title": "Other plain chat",
            "updatedAt": "2026-08-12T00:00:00Z",
            "cwd": "/tmp"
        }),
    ];

    let (tx_a, rx_a) = h.listener();
    let cache_a = h.cache_dir().join("plain-a");
    let core_a = Core::new(
        Box::new(RecordingListener::new(tx_a)),
        cache_a.to_string_lossy().into_owned(),
    );
    let (tx_b, rx_b) = h.listener();
    let cache_b = h.cache_dir().join("plain-b");
    let core_b = Core::new(
        Box::new(RecordingListener::new(tx_b)),
        cache_b.to_string_lossy().into_owned(),
    );
    core_a.connect(config_for(port, "plain-a"));
    wait_for(&rx_a, |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)), "plain A Ready");
    core_b.connect(config_for(port, "plain-b"));
    wait_for(&rx_b, |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)), "plain B Ready");

    core_a.list_sessions();
    wait_for(&rx_a, |ev| matches!(ev, Ev::Sessions(rows) if rows.iter().any(|row| row.id == "sess-shared")), "plain A list");
    core_b.list_sessions();
    wait_for(&rx_b, |ev| matches!(ev, Ev::Sessions(rows) if rows.iter().any(|row| row.id == "sess-shared")), "plain B list");
    core_a.open_session("sess-shared".to_string());
    wait_for(&rx_a, |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)), "plain A open");
    core_b.open_session("sess-shared".to_string());
    wait_for(&rx_b, |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)), "plain B open");

    core_b.send_prompt(
        grouse_core::Prompt {
            blocks: vec![grouse_core::PromptBlock::Text {
                text: "from plain B".to_string(),
            }],
        },
        Some(grouse_core::SendExpect {
            session_id: "sess-shared".to_string(),
        }),
    );
    wait_for(&rx_b, |ev| matches!(ev, Ev::RunEnded(_, _)), "plain B turn end");

    // The fake persisted B's turn. A standard notification starts A's refresh;
    // no Goose session/info probe is needed or allowed on this endpoint.
    server.push_notification_to_connection(
        0,
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-shared",
                "update": {
                    "sessionUpdate": "session_info_update",
                    "title": "Shared plain chat (remote write)",
                    "updatedAt": "2026-08-12T16:00:00.000Z"
                }
            }
        }),
    );
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Touched(id, _, _) if id == "sess-shared"),
        "plain A touch",
    );
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Syncing)),
        "plain A automatic resync",
    );
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "plain A resync Ready",
    );

    let texts: Vec<String> = core_a
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    for expected in ["history row 0", "history row 1", "history row 2"] {
        assert_eq!(
            texts.iter().filter(|text| text.contains(expected)).count(),
            1,
            "missing or duplicate {expected}: {texts:?}"
        );
    }
    assert!(!core_a.window().has_older);
    assert!(!core_a.window().cached);
    // The plain resync must leave an authoritative, fresh cache stamp too;
    // otherwise the next open needlessly downloads the whole transcript again.
    let cache_a_store = grouse_core::cache::CacheStore::new_for_inspection(cache_a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while cache_a_store.load_transcript("sess-shared").map(|(_, stamp, _)| stamp)
        != Some("2026-08-12T16:00:00.000Z".to_string())
    {
        assert!(
            Instant::now() < deadline,
            "plain resync did not refresh the cache timestamp: {:?}",
            cache_a_store.load_transcript("sess-shared")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let final_b: Vec<String> = core_b
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert!(final_b.iter().any(|text| text.contains("from plain B from fake goose")));
    assert!(!final_b.iter().any(|text| text.contains("history row 1") || text.contains("history row 2")));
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
    assert!(goose_frames.is_empty(), "plain two-client sync emitted Goose RPCs: {goose_frames:?}");

    core_a.disconnect();
    core_b.disconnect();
}
