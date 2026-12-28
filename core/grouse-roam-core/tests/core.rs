// SPDX-License-Identifier: AGPL-3.0-or-later

//! JVM-independent identity and card tests. The dead-relay dial test lives in
//! `src/lib.rs`, where it can use a short test-only timeout without changing the
//! production bound.
//!
//! The full end-to-end (core ↔ `goose serve --roam`) needs a built goose and a
//! relay; see `tests/e2e.rs` (ignored) for the shape.

use grouse_roam_core::{card_fingerprint, identity_generate, identity_public_key};
use base64::Engine;

#[test]
fn identity_round_trip_is_stable() {
    let secret = identity_generate();
    // Public key derived from the same secret must be identical every time.
    let pk1 = identity_public_key(&secret).unwrap();
    let pk2 = identity_public_key(&secret).unwrap();
    assert_eq!(pk1, pk2);
    assert!(pk1.len() >= 16, "public key should be a hex node id");
}

#[test]
fn identity_rejects_garbage() {
    assert!(identity_public_key("not-base64!!").is_err());
    assert!(identity_public_key("").is_err());
    // 31 bytes is not a 32-byte secret key.
    let short = base64::engine::general_purpose::STANDARD.encode([0u8; 31]);
    assert!(identity_public_key(&short).is_err());
}

#[test]
fn card_round_trip_and_fingerprint() {
    let key = iroh::SecretKey::generate();
    let card = goose_roaming::ConnectionCard::new(
        iroh::EndpointId::from(key.public()),
        vec!["https://relay.example.com".to_string()],
    );
    let encoded = card.encode().unwrap();
    let fp = card_fingerprint(&encoded).unwrap();
    assert!(!fp.is_empty());
    assert_eq!(card.fingerprint(), fp, "fingerprint must be stable across encode/decode");

    // Garbage cards are rejected, not misread.
    assert!(card_fingerprint("junk").is_err());
    assert!(card_fingerprint("").is_err());
}
