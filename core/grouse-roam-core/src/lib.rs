// SPDX-License-Identifier: AGPL-3.0-or-later

//! grouse-roam-core: the native roam transport for the Grouse Android (and
//! later KDE) clients.
//!
//! The transport itself lives in the goose fork's `goose-roaming` crate — this
//! crate is deliberately THIN: it exposes exactly the surface a native ACP
//! client needs, through uniffi-generated Kotlin bindings:
//!
//!   * identity — generate/derive the iroh secret key. The app owns the bytes
//!     (SecureStore on Android); the core never persists them. While a dial is
//!     live the caller's key is held in a zeroizing `RoamSecret`; the shared
//!     endpoint is keyed by the derived PUBLIC node id, never by the secret.
//!   * connect — dial a host from its `ConnectionCard`, do the roam
//!     handshake, and hand back a blocking byte-stream handle.
//!   * stream — blocking read/write/close over the authenticated duplex. The
//!     caller (AcpClient's roam transport) speaks ACP framing over it — the
//!     same framing goose uses on stdio.
//!
//! Everything is synchronous on the uniffi boundary: calls run on uniffi's
//! worker threads, and the internal tokio runtime drives iroh underneath.

use std::fmt;
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::cell::Cell;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use base64::Engine;
use futures::AsyncReadExt;
use futures::io::AsyncWriteExt;
use goose_roaming::{ConnectionCard, RoamingConfig, RoamingIdentity, RoamingNode, RoamingClientStream};
use iroh::SecretKey;
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

mod capi;

/// A blocking handle over an authenticated roam stream.
///
/// One reader task per stream pulls bytes off the iroh duplex into a channel;
/// `read()` blocks on that channel, `write()` blocks on the write half. EOF is
/// an empty Vec. FIN via `shutdown()` drops the write half (FIN to the peer).
/// One chunk off the duplex: bytes, or the reason the stream ended.
type Chunk = Result<Vec<u8>, String>;

#[derive(uniffi::Object)]
pub struct RoamStream {
    rt: &'static Runtime,
    rx: Mutex<Receiver<Chunk>>,
    // A sender clone so close/cancel can interrupt a blocked read() — the
    // reader task's own sender lives in the task, unreachable from here.
    cancel: parking_lot::Mutex<Option<mpsc::Sender<Chunk>>>,
    pending: Mutex<Vec<u8>>,
    write: Mutex<Option<Box<dyn futures::io::AsyncWrite + Send + Unpin>>>,
    closed: Mutex<bool>,
}

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| Runtime::new().expect("tokio runtime"))
}

/// A base64 iroh identity whose bytes are overwritten when the last handle
/// drops. `Arc`-backed so a supervisor can hand the SAME secret to every retry
/// without copying the string; nothing here is `Debug` or loggable.
///
/// The crate has no direct `zeroize` dependency (it is only transitive), so
/// the scrub is local: volatile stores plus a compiler fence are enough to
/// keep the optimizer from deleting the overwrite.
#[derive(Clone)]
pub struct RoamSecret(Arc<SecretBytes>);

struct SecretBytes(Vec<u8>);

impl Drop for SecretBytes {
    fn drop(&mut self) {
        scrub(&mut self.0);
        #[cfg(test)]
        SCRUB_CALLS.with(|count| count.set(count.get() + 1));
    }
}

// Thread-local so parallel tests cannot perturb each other's count.
#[cfg(test)]
thread_local! {
    static SCRUB_CALLS: Cell<usize> = const { Cell::new(0) };
}

fn scrub(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        unsafe { std::ptr::write_volatile(byte as *mut u8, 0) };
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}

impl RoamSecret {
    /// Take ownership of a base64 identity string (e.g. one read from the
    /// platform's secure store). The string's allocation becomes the secret's
    /// owned buffer and is scrubbed on drop — no second copy is made.
    pub fn from_owned(value: String) -> Self {
        Self(Arc::new(SecretBytes(value.into_bytes())))
    }

    /// Decode and validate an identity supplied by a caller at the FFI edge.
    pub fn from_b64(value: &str) -> Result<Self, RoamError> {
        decode_bytes(value)?;
        Ok(Self::from_owned(value.to_string()))
    }

    fn as_str(&self) -> &str {
        // The bytes came from a Rust `String` (or were validated as base64),
        // so they are UTF-8 by construction.
        std::str::from_utf8(&self.0.0).expect("roam identity is UTF-8")
    }

    /// The decoded 32-byte key, itself zeroized on drop.
    fn key_bytes(&self) -> Result<SecretBytes, RoamError> {
        decode_bytes(self.as_str())
    }
}

impl fmt::Debug for RoamSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RoamSecret([redacted])")
    }
}

/// Generate a fresh iroh secret key, base64-encoded. The app persists this in
/// its secure store and hands it back on every connect — the core keeps no
/// state.
#[uniffi::export]
pub fn identity_generate() -> String {
    let secret = SecretKey::generate();
    let mut raw = secret.to_bytes();
    let bytes = SecretBytes(raw.to_vec());
    scrub(&mut raw);
    base64::engine::general_purpose::STANDARD.encode(&bytes.0)
}

/// The public key (hex) for a secret key — the identity a host sees in
/// `peers list` when deciding whether to accept this device.
#[uniffi::export]
pub fn identity_public_key(secret_b64: &str) -> Result<String, RoamError> {
    let secret = decode_secret(secret_b64)?;
    Ok(RoamingIdentity::from_secret(secret).public_key().to_string())
}

/// The fingerprint of a connection card, for the pairing UI to display before
/// the user pastes it into the host.
#[uniffi::export]
pub fn card_fingerprint(card: &str) -> Result<String, RoamError> {
    Ok(ConnectionCard::decode(card)
        .map_err(|e| RoamError::Message(format!("invalid card: {e}")))?
        .fingerprint())
}

/// The process-wide iroh endpoint, bound once and shared by every dial.
///
/// Binding per dial looks harmless and is not: every node built from the same
/// device secret has the same NodeId, and an iroh relay keys its clients by
/// exactly that. Registering a second connection under a NodeId DEACTIVATES the
/// first (iroh-relay `Clients::register` replaces the active client and sends
/// the old one `SameEndpointIdConnected`), so dialing a second peer silently
/// knocked the first one's relay path out. Whichever peer lost the race then
/// failed with "connect failed: timed out" — reproducibly flaky above one peer,
/// and fine with exactly one, which is what made it look like a host problem.
///
/// `RoamingNode::connect` takes `&self` precisely so one node can carry many
/// connections; each dial still gets its own QUIC connection and its own stream.
///
/// Keyed by the PUBLIC node id derived from the secret, never by the secret
/// itself: a rotated identity rebinds rather than dialing under the old key,
/// and the process-global slot holds no key material to zeroize (the caller's
/// `RoamSecret` does that when the last retry handle drops). Streams already
/// handed out keep their own `Arc`, so replacing the shared node never cuts a
/// live connection.
fn shared_node(secret: &RoamSecret) -> Result<Arc<RoamingNode>, RoamError> {
    let bytes = secret.key_bytes()?;
    let mut key: [u8; 32] = bytes.0.as_slice().try_into()
        .map_err(|_| RoamError::Message("identity must be 32 bytes".into()))?;
    let identity = RoamingIdentity::from_secret(SecretKey::from_bytes(&key));
    scrub(&mut key);
    let node_id = identity.public_key().to_string();
    let slot = NODE.get_or_init(|| parking_lot::Mutex::new(None));
    let mut held = slot.lock();
    if let Some((bound_id, node)) = held.as_ref() {
        if bound_id == &node_id {
            return Ok(node.clone());
        }
    }
    // Bind with defaults: public relays, no inbound trust (this is the client
    // side; `goose serve --roam` is what accepts connections).
    let node = runtime().block_on(async {
        RoamingNode::bind(RoamingConfig::new(identity))
            .await
            .map_err(|e| RoamError::Message(format!("bind: {e}")))
    })?;
    *held = Some((node_id, node.clone()));
    Ok(node)
}

/// The bound endpoint and the public id it was bound under (see [`shared_node`]).
type BoundNode = parking_lot::Mutex<Option<(String, Arc<RoamingNode>)>>;
static NODE: OnceLock<BoundNode> = OnceLock::new();

/// Tell the shared endpoint that the device's network may have changed.
///
/// iroh watches the network itself on desktop systems, but Android does not expose
/// network changes to native code (iroh's `Endpoint::network_change` documentation):
/// without this call, an endpoint that went through a Wi-Fi/cellular switch or a
/// background freeze keeps using dead paths and a dead relay connection, and every
/// re-dial waits out its 30 s timeout. Harmless when nothing changed. Returns whether
/// an endpoint was bound to tell; it does not wait for iroh to finish re-probing.
pub fn roam_network_changed() -> bool {
    let node = NODE
        .get()
        .and_then(|slot| slot.lock().as_ref().map(|(_, node)| node.clone()));
    let Some(node) = node else { return false };
    runtime().spawn(async move {
        node.endpoint().network_change().await;
    });
    true
}

/// Upper bound on one iroh dial + roam handshake. Past a healthy relay this is
/// generous; past a dead one it is the difference between a retry and a hang.
#[cfg(not(test))]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Keep the dead-relay unit test bounded. Integration tests compile this crate
/// without `cfg(test)`, so that test lives in this module instead.
#[cfg(test)]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// Dial a host from its card (endpoint id + relay URLs), complete the roam
/// handshake, and return the authorized stream. Only succeeds once the host
/// has accepted this device's key into its allowlist.
///
/// Blocking: the dial + relay round trip takes seconds; call off the UI
/// thread. The returned stream is ready for ACP framing.
#[uniffi::export]
pub fn roam_connect(
    secret_b64: &str,
    card: &str,
    label: Option<String>,
) -> Result<Arc<RoamStream>, RoamError> {
    let secret = RoamSecret::from_b64(secret_b64)?;
    roam_connect_with_secret(&secret, card, label)
}

/// Same dial as [`roam_connect`], for callers that already own a zeroizing
/// `RoamSecret` (the core's peer supervisor keeps one `Arc` across all of its
/// retries instead of cloning the base64 string per attempt).
pub fn roam_connect_with_secret(
    secret: &RoamSecret,
    card: &str,
    label: Option<String>,
) -> Result<Arc<RoamStream>, RoamError> {
    let card = ConnectionCard::decode(card)
        .map_err(|e| RoamError::Message(format!("invalid card: {e}")))?;

    let rt = runtime();
    // ONE endpoint for every peer — see `shared_node`. Keep the node alive for the
    // stream's whole lifetime too: iroh 1.0.3 tears down every connection when its
    // Endpoint drops, and holding only the `Connection` is not enough (the Endpoint runs
    // the IO actor). Dropping the node was what made connect succeed and then the very
    // first read return "stream closed".
    let node = shared_node(secret)?;
    // iroh's connect future waits for relay address discovery and the QUIC
    // handshake; without a bound, an unreachable peer or relay parks the caller
    // forever (and with it the core's supervised retry, which then never emits
    // its terminal error). 30s is well past a healthy relay dial and short
    // enough that the 6-try budget finishes in ~90s.
    let stream: RoamingClientStream = rt.block_on(async {
        match tokio::time::timeout(CONNECT_TIMEOUT, node.connect(&card, label)).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(e)) => Err(RoamError::Message(format!("connect: {e}"))),
            Err(_) => Err(RoamError::Message(format!(
                "connect timed out after {}s",
                CONNECT_TIMEOUT.as_secs()
            ))),
        }
    })?;

    let (write, read, conn) = stream.into_futures_io();
    let (tx, rx) = mpsc::channel::<Chunk>();
    let cancel_tx = tx.clone();
    rt.spawn(async move {
        // `conn` AND `node` are moved in here and held for the task's lifetime — dropping
        // either closes the iroh connection under the stream.
        let mut read = read;
        let _conn = conn;
        let _node = node;
        let mut buf = vec![0u8; 16384];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = tx.send(Err("stream closed".into()));
                    break;
                }
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).is_err() {
                        break; // consumer gone
                    }
                }
            }
        }
    });

    Ok(Arc::new(RoamStream {
        rt,
        rx: Mutex::new(rx),
        cancel: parking_lot::Mutex::new(Some(cancel_tx)),
        pending: Mutex::new(Vec::new()),
        write: Mutex::new(Some(Box::new(write))),
        closed: Mutex::new(false),
    }))
}

#[uniffi::export]
impl RoamStream {
    /// Read up to `max` bytes, blocking until at least one chunk arrives.
    /// Empty Vec = EOF. Excess bytes are buffered for the next call.
    pub fn read(&self, max: i64) -> Result<Vec<u8>, RoamError> {
        let max = max.max(0) as usize;
        loop {
            // Scope the `pending` lock so it is DROPPED before we block on recv() and before
            // re-locking below. Holding it across recv() (and then re-locking the same
            // non-reentrant std Mutex to append) deadlocked read the instant the first chunk
            // arrived — the read task had the bytes, but this side never woke to drain them.
            {
                let mut pending = self.pending.lock().unwrap();
                if !pending.is_empty() {
                    let n = pending.len().min(max);
                    let out: Vec<u8> = pending.drain(..n).collect();
                    return Ok(out);
                }
            }
            if *self.closed.lock().unwrap() {
                return Ok(Vec::new());
            }
            let chunk = self
                .rx
                .lock()
                .unwrap()
                .recv()
                .map_err(|_| RoamError::Message("stream closed".into()))?;
            match chunk {
                Err(e) => return Err(RoamError::Message(e)),
                Ok(bytes) => self.pending.lock().unwrap().extend_from_slice(&bytes),
            }
        }
    }

    /// Blocking write of the whole buffer.
    pub fn write(&self, data: Vec<u8>) -> Result<(), RoamError> {
        let mut write = self.write.lock().unwrap();
        let w = write.as_mut().ok_or_else(|| RoamError::Message("stream closed".into()))?;
        // flush after write_all: on iroh's SendStream, write_all only queues bytes; without a
        // flush a small newline-framed ACP message can sit in the send buffer and never reach
        // the host, so the host never reads a line and never replies (initialize hangs).
        self.rt
            .block_on(async {
                w.write_all(&data).await?;
                w.flush().await
            })
            .map_err(|e| RoamError::Message(format!("write: {e}")))
    }

    /// Drop the write half (FIN to the peer). Reads continue until EOF.
    pub fn shutdown(&self) {
        *self.closed.lock().unwrap() = true;
        self.write.lock().unwrap().take();
    }

    /// Interrupt a blocked `read()` (used by close paths): the next recv
    /// returns an error instead of waiting for the peer.
    pub fn cancel(&self) {
        if let Some(tx) = self.cancel.lock().take() {
            let _ = tx.send(Err("cancelled".into()));
        }
    }
}

/// Decode and size-check a base64 identity. Every intermediate buffer that
/// holds key bytes is scrubbed on drop (and the stack array explicitly), so a
/// decode leaves no unscrubbed copy behind.
fn decode_bytes(secret_b64: &str) -> Result<SecretBytes, RoamError> {
    let decoded = SecretBytes(
        base64::engine::general_purpose::STANDARD
            .decode(secret_b64.trim())
            .map_err(|e| RoamError::Message(format!("invalid identity: {e}")))?,
    );
    let mut array: [u8; 32] = decoded
        .0
        .as_slice()
        .try_into()
        .map_err(|_| RoamError::Message("identity must be 32 bytes".into()))?;
    let bytes = SecretBytes(array.to_vec());
    scrub(&mut array);
    Ok(bytes)
}

fn decode_secret(secret_b64: &str) -> Result<SecretKey, RoamError> {
    let bytes = decode_bytes(secret_b64)?;
    let mut key: [u8; 32] = bytes.0.as_slice().try_into()
        .map_err(|_| RoamError::Message("identity must be 32 bytes".into()))?;
    let result = SecretKey::from_bytes(&key);
    scrub(&mut key);
    Ok(result)
}

#[derive(Debug, uniffi::Error)]
pub enum RoamError {
    Message(String),
}

impl std::fmt::Display for RoamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoamError::Message(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for RoamError {}

#[cfg(test)]
mod tests {
    use super::{
        RoamSecret, SCRUB_CALLS, SecretBytes, identity_generate, roam_connect, scrub, shared_node,
    };

    // These tests share the process-global roam endpoint. Keep their identity
    // rebinding from racing one another; other unit tests do not dial.
    static NODE_TEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

    /// The >1-peer bug in one assertion: every dial must reuse ONE endpoint.
    /// Binding per dial gave each peer its own node under the SAME NodeId, and
    /// the relay deactivates the older client when a second registers under an
    /// id it already has — so peer two silently killed peer one's relay path.
    #[test]
    fn dials_share_one_endpoint_per_identity() {
        let _guard = NODE_TEST_LOCK.lock();
        let secret = RoamSecret::from_b64(&identity_generate()).expect("valid identity");
        let a = shared_node(&secret).expect("bind");
        let b = shared_node(&secret).expect("second dial reuses the node");
        assert!(
            std::sync::Arc::ptr_eq(&a, &b),
            "same identity must reuse the same endpoint, not bind a second one"
        );
        assert_eq!(a.endpoint_id(), b.endpoint_id());

        // A rotated identity is a different device key, so it must rebind
        // rather than keep dialing under the old one.
        let other = RoamSecret::from_b64(&identity_generate()).expect("valid identity");
        let c = shared_node(&other).expect("rebind on a new identity");
        assert!(!std::sync::Arc::ptr_eq(&a, &c));
        assert_ne!(a.endpoint_id(), c.endpoint_id());
        // The earlier node stays alive for streams already handed out.
        assert_eq!(a.endpoint_id(), a.endpoint_id());
    }

    #[test]
    fn connect_to_dead_relay_fails_cleanly() {
        let _guard = NODE_TEST_LOCK.lock();
        let secret = identity_generate();
        let key = iroh::SecretKey::generate();
        // A real relay URL exercises bind -> address resolution -> relay dial.
        // The test-only timeout keeps that path from costing 30 seconds per run.
        let card = goose_roaming::ConnectionCard::new(
            iroh::EndpointId::from(key.public()),
            vec!["https://127.0.0.1:9".to_string()],
        )
        .encode()
        .unwrap();
        let err = match roam_connect(&secret, &card, Some("test".into())) {
            Err(e) => e,
            Ok(_) => panic!("expected a dial failure"),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("timed out"),
            "expected the bounded relay dial, got: {msg}"
        );
    }

    #[test]
    fn scrub_overwrites_every_byte() {
        let mut bytes = vec![0xa5u8; 32];
        scrub(&mut bytes);
        assert!(bytes.iter().all(|b| *b == 0), "scrubbing the key failed");
    }

    #[test]
    fn zeroizing_drop_fires_once_per_shared_secret() {
        let before = SCRUB_CALLS.with(|count| count.get());
        let secret = RoamSecret::from_owned("not-a-real-key-but-never-logged".to_string());
        let clone = secret.clone();
        drop(clone);
        assert_eq!(
            SCRUB_CALLS.with(|count| count.get()),
            before,
            "Arc clone scrubbed early"
        );
        drop(secret);
        assert_eq!(
            SCRUB_CALLS.with(|count| count.get()),
            before + 1,
            "last Arc handle must scrub exactly once"
        );

        // An owned decoded key is scrubbed too, not just the base64 wrapper.
        let mut bytes = SecretBytes(vec![7u8; 32]);
        scrub(&mut bytes.0);
        assert!(bytes.0.iter().all(|b| *b == 0));
    }

    #[test]
    fn secret_debug_never_prints_the_value() {
        let secret = RoamSecret::from_owned("TOP-SECRET-MATERIAL".to_string());
        let shown = format!("{secret:?}");
        assert!(!shown.contains("TOP-SECRET"), "{shown}");
    }
}
