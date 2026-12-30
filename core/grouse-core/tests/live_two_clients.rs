// SPDX-License-Identifier: AGPL-3.0-or-later

//! Opt-in proof against a real `goose serve` endpoint.
//!
//! Run with a live server and its secret in the environment:
//! `cargo test --test live_two_clients -- --ignored --nocapture`.
//! No secret is printed or written to the repository.

#![allow(dead_code, unused_macros, unused_imports)]

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use grouse_core::{ConnectionStatus, Core, Prompt, PromptBlock, SendExpect};

mod test_support;
use test_support::*;

fn live_config(port: u16, client_id: &str) -> grouse_core::ServerConfig {
    let secret = std::env::var("GOOSE_SERVER__SECRET_KEY")
        .or_else(|_| std::env::var("GOOSE_SECRET_KEY"))
        .expect("GOOSE_SERVER__SECRET_KEY (or GOOSE_SECRET_KEY) for the live probe");
    grouse_core::ServerConfig {
        host: std::env::var("GROUSE_LIVE_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        port: std::env::var("GROUSE_LIVE_PORT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(port),
        secret_key: secret,
        use_tls: std::env::var("GROUSE_LIVE_TLS").map_or(true, |value| value != "0"),
        accept_invalid_certs: true,
        ca_cert_pem: None,
        cwd: "/tmp".into(),
        auto_connect: false,
        client_id: client_id.into(),
        initial_recipe_id: None,
        initial_project_id: None,
    }
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !predicate() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "requires a live goose serve endpoint and its secret"]
fn real_goose_two_clients_observe_a_server_owned_write() {
    let h = spine_harness();
    let port = 3284;
    let (tx_a, rx_a) = h.listener();
    let core_a = Core::new(
        Box::new(RecordingListener::new(tx_a)),
        h.cache_dir().join("live-a").to_string_lossy().into_owned(),
    );
    let (tx_b, rx_b) = h.listener();
    let core_b = Core::new(
        Box::new(RecordingListener::new(tx_b)),
        h.cache_dir().join("live-b").to_string_lossy().into_owned(),
    );

    core_a.connect_attach(live_config(port, "live-a"));
    core_b.connect_attach(live_config(port, "live-b"));
    core_a.new_session(None, None);
    wait_until(
        || core_a.active_session_id().is_some(),
        "the live session to be created",
    );
    let session = core_a.active_session_id().unwrap();
    core_a.open_session(session.clone());
    core_b.open_session(session.clone());
    wait_for(
        &rx_a,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "live A open",
    );
    wait_for(
        &rx_b,
        |ev| matches!(ev, Ev::Status(ConnectionStatus::Ready)),
        "live B open",
    );

    let marker = format!(
        "live-sync-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    core_b.send_prompt(
        Prompt {
            blocks: vec![PromptBlock::Text {
                text: marker.clone(),
            }],
        },
        Some(SendExpect {
            session_id: session.clone(),
        }),
    );
    let turn_end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait_for(
            &rx_b,
            |ev| matches!(ev, Ev::RunEnded(id, _) if id == &session),
            "live B turn end",
        )
    }));
    if turn_end.is_err() {
        eprintln!("live B turn log:\n{}", core_b.turn_log());
        eprintln!("live A turn log:\n{}", core_a.turn_log());
    }
    turn_end.unwrap();

    // This is deliberately not a refresh_session call. A's ordinary
    // notification/freshness-poll path must catch up without a test-driven reload.
    wait_until(
        || {
            core_a
                .rich_transcript()
                .iter()
                .any(|item| item.kind == grouse_core::ItemKind::User && item.text == marker)
        },
        "A to replay B's persisted prompt",
    );
    let texts: Vec<String> = core_a
        .rich_transcript()
        .iter()
        .map(|item| item.text.clone())
        .collect();
    assert_eq!(
        core_a
            .rich_transcript()
            .iter()
            .filter(|item| item.kind == grouse_core::ItemKind::User && item.text == marker)
            .count(),
        1,
        "duplicate user-marker replay rows: {texts:?}"
    );

    core_a.disconnect();
    core_b.disconnect();
}
