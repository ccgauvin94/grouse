// SPDX-License-Identifier: AGPL-3.0-or-later

#![cfg_attr(rustfmt, rustfmt::skip)]
//! Full end-to-end test: this crate's `roam_connect` against a real
//! `goose serve --roam` host over a real relay. Needs infrastructure, so it is
//! ignored by default:
//!
//!   1. A relay: `cargo run -p iroh-relay --bin iroh-relay` (or set
//!      `GOOSE_ROAM_RELAYS` on the host).
//!   2. A host built from the fork with roaming enabled:
//!      `cargo build --features roaming --bin goose` then
//!      `goose serve --roam` with a trust file.
//!   3. Supply a persistent identity and its encoded connection card:
//!      `ROAM_TEST_SECRET` is the base64-encoded 32-byte iroh identity and
//!      `ROAM_TEST_CARD` is the card's encoded form. The host must already
//!      have accepted that identity's public key (`goose roam peers accept
//!      <key>`); generating a fresh key on every run would require repeating
//!      that enrollment. The test prints the public key before dialing so it
//!      can be checked against the host's accepted-peer list.
//!   4. Run with: `cargo test --test e2e -- --ignored --nocapture`.
//!
//! This is a live transport smoke test, not a scripted reconnect test. It
//! proves only that an accepted identity can dial and complete one ACP
//! initialize exchange; it does not prove supervisor redial or session resume.

use grouse_roam_core::{identity_public_key, roam_connect};

#[test]
#[ignore = "requires a live serve --roam host, relay, and accepted ROAM_TEST_SECRET"]
fn connect_to_live_host_and_do_acp_initialize() {
    let secret = std::env::var("ROAM_TEST_SECRET").expect(
        "ROAM_TEST_SECRET must be set to the base64 identity already accepted by the host",
    );
    let card = std::env::var("ROAM_TEST_CARD").expect("ROAM_TEST_CARD must be set");
    let public_key = identity_public_key(&secret).expect("ROAM_TEST_SECRET must be valid");
    eprintln!("dialing with host-accepted roam identity {public_key}");
    let stream = roam_connect(&secret, &card, Some("grouse-core-test".into()))
        .expect("dial + handshake should succeed against an accepting host");

    // Roam uses the same newline-delimited ACP framing as goose stdio. The
    // terminating newline is part of the request, not optional whitespace.
    let mut frame = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}"#.to_vec();
    frame.push(b'\n');
    stream.write(frame).expect("write initialize frame");

    // Read complete newline-delimited frames, retaining a partial trailing
    // frame across chunks. There is only one outstanding request, so a result
    // frame is the initialize reply; still check its id when it is present.
    let mut acc = Vec::new();
    loop {
        let chunk = stream.read(16384).expect("read");
        if chunk.is_empty() {
            panic!("EOF before initialize reply");
        }
        acc.extend_from_slice(&chunk);
        while let Some(newline) = acc.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = acc.drain(..=newline).collect();
            let text = String::from_utf8_lossy(&line);
            if text.contains("\"result\"") {
                assert!(
                    text.contains("\"id\""),
                    "initialize result has no id: {text}"
                );
                assert!(
                    text.contains("\"id\":1") || text.contains("\"id\": 1"),
                    "initialize result is not for id 1: {text}"
                );
                stream.shutdown();
                return;
            }
        }
    }
}
