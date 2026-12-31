// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared fixtures for the wire suite: the event recorder, a unique cache dir
//! per test, the strict fake-goose protocol oracle, and the small macros that
//! make a new regression a handful of lines.
//!
//! Integration targets include this module. Every harness gets a private cache
//! dir. Ordinary spine tests do not construct the independent unstable shim;
//! that test has its own target because the shim resolves the process-global
//! current connection. A listener addition changes `Ev`/`RecordingListener`
//! here, not every test.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use async_tungstenite::tungstenite::Message as WsMessage;
use futures::stream::StreamExt;
use grouse_core::{
    ConfigOption, ConnectionStatus, Core, CoreListener, ElicitationRequest, GrouseUnstable,
    GrouseUnstableListener, PermissionRequest, ProjectSummary, SessionSummary, SlashCommand, TranscriptOp,
};
pub(crate) use parking_lot::Mutex;
use serde_json::{Value, json};

// Vec<String> images on Item outsize some other variant enough to trip
// clippy's variant-size lint; boxing over the whole recording surface is not
// worth the churn for a test-only type.
#[allow(clippy::large_enum_variant)]
#[allow(dead_code)] // full listener surface; tests match a subset
#[derive(Debug)]
pub(crate) enum Ev {
    Status(ConnectionStatus),
    Sessions(Vec<SessionSummary>),
    Item(TranscriptOp),
    Usage(i64, i64, f64, String),
    RunEnded(String, String),
    Speak(String),
    Config(Vec<ConfigOption>),
    Permission(PermissionRequest),
    Elicitation(ElicitationRequest),
    Touched(String, String, String),
    Projects(Vec<ProjectSummary>),
    RoamPeerStatus(String, String),
    RoamSessions(String, Vec<SessionSummary>),
    PeerNewSession(String, String),
    ActiveRun(String, String),
    Commands(Vec<SlashCommand>),
    /// An open/resume failed; nothing was substituted (grouse#19).
    OpenFailed(String, String),
    /// `on_replay_progress(session, loaded, total, done)`: the client's loading bar.
    Progress(String, i64, i64, bool),
    Tasks(String),
}

pub(crate) struct RecordingListener {
    tx: Sender<Ev>,
}

impl RecordingListener {
    pub(crate) fn new(tx: Sender<Ev>) -> Self {
        Self { tx }
    }
}

impl CoreListener for RecordingListener {
    fn on_session_opened(&self, _session_id: String) {}
    fn on_advisor_report(&self, _: String, _: Vec<grouse_core::AdvisorNote>) {}
    fn on_hidden_work(&self, _kind: String, _count: i32) {}

    fn on_sensitivity(&self, _data: String) {}
    fn on_thread_timeline(&self, _label: String, _rows: Vec<grouse_core::TimelineRow>) {}
    fn on_thread_ready(&self, _: String, _: String) {}
    fn on_file(&self, _: grouse_core::FileEvent) {}
    fn on_replay_progress(&self, session: String, loaded: i64, total: i64, done: bool) {
        let _ = self.tx.send(Ev::Progress(session, loaded, total, done));
    }

    fn on_status(&self, status: ConnectionStatus) {
        let _ = self.tx.send(Ev::Status(status));
    }
    fn on_sessions(&self, sessions: Vec<SessionSummary>) {
        let _ = self.tx.send(Ev::Sessions(sessions));
    }
    fn on_item(&self, op: TranscriptOp) {
        let _ = self.tx.send(Ev::Item(op));
    }
    fn on_usage(&self, used: i64, size: i64, cost: f64, currency: String) {
        let _ = self.tx.send(Ev::Usage(used, size, cost, currency));
    }
    fn on_run_ended(&self, session_id: String, stop_reason: String) {
        let _ = self.tx.send(Ev::RunEnded(session_id, stop_reason));
    }
    fn on_speak(&self, text: String) {
        let _ = self.tx.send(Ev::Speak(text));
    }
    fn on_config(&self, options: Vec<ConfigOption>) {
        let _ = self.tx.send(Ev::Config(options));
    }
    fn on_permission_request(&self, request: PermissionRequest) {
        let _ = self.tx.send(Ev::Permission(request));
    }
    fn on_elicitation_request(&self, request: ElicitationRequest) {
        let _ = self.tx.send(Ev::Elicitation(request));
    }
    fn on_session_deleted(&self, _: String) {}
    fn on_session_touched(&self, session_id: String, title: String, updated_at: String) {
        let _ = self.tx.send(Ev::Touched(session_id, title, updated_at));
    }
    fn on_projects(&self, projects: Vec<ProjectSummary>) {
        let _ = self.tx.send(Ev::Projects(projects));
    }
    fn on_roam_peer_status(&self, label: String, status: String) {
        let _ = self.tx.send(Ev::RoamPeerStatus(label, status));
    }
    fn on_roam_sessions(&self, label: String, sessions: Vec<SessionSummary>) {
        let _ = self.tx.send(Ev::RoamSessions(label, sessions));
    }
    fn on_peer_new_session(&self, label: String, session_id: String) {
        let _ = self.tx.send(Ev::PeerNewSession(label, session_id));
    }
    fn on_commands(&self, commands: Vec<SlashCommand>) {
        let _ = self.tx.send(Ev::Commands(commands));
    }
    fn on_active_run(&self, session_id: String, run_id: String) {
        let _ = self.tx.send(Ev::ActiveRun(session_id, run_id));
    }
    fn on_session_open_failed(&self, session_id: String, message: String) {
        let _ = self.tx.send(Ev::OpenFailed(session_id, message));
    }
    fn on_tasks(&self, tasks: String) {
        let _ = self.tx.send(Ev::Tasks(tasks));
    }
}

/// Events from the independently constructed unstable shim. Kept separate from
/// `Ev` (the Core's listener): the shim has its own callback interface, and the
/// wire test needs to tell its config replies apart from Core paint events.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UEv {
    ConfigValue(String, String),
    Elicitation(grouse_core::SessionOwner, String, String, String),
    Error(String, String),
}

#[allow(dead_code)] // used by the unstable_wire integration target
struct UnstableRecorder {
    tx: Sender<UEv>,
}

#[allow(dead_code)]
impl UnstableRecorder {
    fn new(tx: Sender<UEv>) -> Self {
        Self { tx }
    }
}

macro_rules! ignored_unstable_callbacks {
    ($($method:ident($($arg:ident: $ty:ty),*)),* $(,)?) => {
        $(
            fn $method(&self, $($arg: $ty),*) {}
        )*
    };
}

impl GrouseUnstableListener for UnstableRecorder {
    ignored_unstable_callbacks! {
        on_export(_data: String),
        on_recipe_params(_owner: grouse_core::SessionOwner, _request_id: String, _parameters: String),
        on_compaction_status(_message: String),
        on_usage(_used: i64, _size: i64, _cost: f64),
        on_message_usage(_output_tokens: u64, _elapsed_ms: u64, _time_to_first_token_ms: u64, _cost: f64),
        on_app_resource(_key: String, _html: String),
        on_recipes(_recipes: String),
        on_schedules(_schedules: String),
        on_projects(_projects: String),
        on_skills(_skills: String),
        on_tools(_session_id: String, _tools: String),
        on_extensions(_extensions: String),
        on_session_extensions(_session_id: String, _extensions: String),
        on_extension_catalog(_session_id: String, _extensions: String),
        on_supported_models(_provider: String, _models: String),
        on_providers(_providers: String),
        on_peer_providers(_peer: String, _providers: String),
        on_session_probe(_session_id: String, _updated_at: String, _message_count: i64),
        on_context_report(_session_id: String, _report: String),
        on_tool_result(_text: String, _is_error: bool),
        on_dictation_config(_providers: String),
        on_transcript(_text: String),
    }

    fn on_config_value(&self, key: String, value: String) {
        let _ = self.tx.send(UEv::ConfigValue(key, value));
    }

    fn on_elicitation(
        &self,
        owner: grouse_core::SessionOwner,
        request_id: String,
        schema: String,
        session_id: String,
    ) {
        let _ = self
            .tx
            .send(UEv::Elicitation(owner, request_id, schema, session_id));
    }

    fn on_error(&self, method: String, message: String) {
        let _ = self.tx.send(UEv::Error(method, message));
    }
}

/// Wait for a shim event matching `pred`, skipping unrelated traffic.
#[allow(dead_code)] // used by the unstable_wire integration target
pub(crate) fn wait_for_unstable<F: Fn(&UEv) -> bool>(
    rx: &Receiver<UEv>,
    pred: F,
    what: &str,
) -> UEv {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) if pred(&ev) => return ev,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => panic!("shim listener dropped while waiting for {what}"),
        }
    }
    panic!("timed out waiting for {what}");
}

/// A rich cache-seed item (the cache is the item list now).
#[allow(dead_code)] // used by the spine integration target
pub(crate) fn item(id: &str, kind: grouse_core::ItemKind, text: &str) -> grouse_core::Item {
    grouse_core::Item {
        created: 0,
        id: id.into(),
        kind,
        text: text.into(),
        detail: String::new(),
        output: String::new(),
        status: String::new(),
        app_key: String::new(),
        calls: Vec::new(),
        thought: String::new(),
        summary: String::new(),
        steps: Vec::new(),
        seq: 0,
        attachments: 0,
        files: Vec::new(),
        images: Vec::new(),
        message_id: String::new(),
        card: String::new(),
    }
}

/// Wait for an event matching `pred`, skipping unrelated traffic.
pub(crate) fn wait_for<F: Fn(&Ev) -> bool>(rx: &Receiver<Ev>, pred: F, what: &str) -> Ev {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) => {
                if pred(&ev) {
                    return ev;
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                panic!("listener dropped while waiting for {what}")
            }
        }
    }
    panic!("timed out waiting for {what}");
}

/// Poll the recorded wire frames for `count` requests of `method`.
/// This is an EVENT wait (a frame arrived), never a sleep past a timer.
pub(crate) fn wait_for_frames(server: &FakeServer, method: &str, count: usize, what: &str) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let frames = server.frames_for(method);
        if frames.len() >= count {
            return frames;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {count} {method} frames ({what})");
}

// ---------------------------------------------------------------------------
// Per-test harness: a private cache dir, a recorder, and a strict fake server
// ---------------------------------------------------------------------------

static HARNESS_SEQ: AtomicU64 = AtomicU64::new(0);

/// RAII cache directory. Removed on drop even when a test panics, so a failed
/// wire test leaves no state behind for the next one.
struct UniqueDir(PathBuf);

impl Drop for UniqueDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct SpineHarness {
    _dir: UniqueDir,
    /// Protocol-oracle findings from the fake server. Any entry fails the test
    /// at harness drop: a misspelled method/param can no longer be answered
    /// with a harmless `{}` and pass unnoticed.
    violations: Arc<Mutex<Vec<String>>>,
}

impl SpineHarness {
    /// The directory handed to `Core::new` (and to cache-seeding tests).
    pub(crate) fn cache_dir(&self) -> PathBuf {
        self._dir.0.join("grouse")
    }

    #[allow(dead_code)] // used by the spine integration target
    pub(crate) fn cache_store(&self) -> grouse_core::cache::CacheStore {
        grouse_core::cache::CacheStore::new_for_inspection(self.cache_dir())
    }

    /// A fresh event recorder. Call once per Core; the receiver is returned to
    /// the test.
    pub(crate) fn listener(&self) -> (Sender<Ev>, Receiver<Ev>) {
        mpsc::channel()
    }

    /// Every Core in the suite is built with this harness's private dir —
    /// never with `String::new()` (the process-global XDG default).
    pub(crate) fn core(&self, tx: Sender<Ev>) -> Arc<Core> {
        Core::new(
            Box::new(RecordingListener::new(tx)),
            self.cache_dir().to_string_lossy().into_owned(),
        )
    }

    /// The unstable shim is constructed independently of `Core` (it resolves the live
    /// connection through the spine registry per call), so tests build it the same way
    /// the C ABI does, with their own recorder.
    #[allow(dead_code)] // used by the unstable_wire integration target
    pub(crate) fn unstable(&self) -> (Arc<GrouseUnstable>, Receiver<UEv>) {
        let (tx, rx) = mpsc::channel();
        (GrouseUnstable::new(Box::new(UnstableRecorder::new(tx))), rx)
    }

    pub(crate) fn server(&self) -> (Arc<FakeServer>, u16) {
        let (port_tx, port_rx) = mpsc::channel();
        let server = FakeServer::spawn(port_tx, self.violations.clone());
        let port = port_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("fake server port");
        (server, port)
    }

    pub(crate) fn violations(&self) -> Vec<String> {
        self.violations.lock().clone()
    }
}

impl Drop for SpineHarness {
    fn drop(&mut self) {
        // Don't double-panic while another assertion is unwinding.
        if !std::thread::panicking() {
            let found = self.violations();
            assert!(
                found.is_empty(),
                "the fake protocol oracle saw unsupported/typo RPCs: {found:#?}"
            );
        }
    }
}

pub(crate) fn spine_harness() -> SpineHarness {
    let seq = HARNESS_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("grouse-spine-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create private harness dir");
    SpineHarness {
        _dir: UniqueDir(dir),
        violations: Arc::new(Mutex::new(Vec::new())),
    }
}

/// The default ServerConfig every wire test starts from. Override the two
/// recipe fields with struct update syntax when a case needs them.
pub(crate) fn server_config(port: u16) -> grouse_core::ServerConfig {
    grouse_core::ServerConfig {
        host: "127.0.0.1".to_string(),
        port,
        secret_key: "test-secret".to_string(),
        use_tls: false,
        accept_invalid_certs: false,
        ca_cert_pem: None,
        cwd: "/tmp".to_string(),
        auto_connect: false,
        client_id: "grouse-core-test".to_string(),
        initial_recipe_id: None,
        initial_project_id: None,
    }
}

/// One line to stand up a wire: recorder → Core with its own cache dir →
/// fake server and port. Returns `(core, server, port, event_rx)`.
#[allow(unused_macros)] // used by the spine integration target
macro_rules! wire {
    ($h:expr) => {{
        let (ev_tx, ev_rx) = $h.listener();
        let core = $h.core(ev_tx);
        let (server, port) = $h.server();
        (core, server, port, ev_rx)
    }};
}
#[allow(unused_imports)] // used by the spine integration target
pub(crate) use wire;

// ---------------------------------------------------------------------------
// Fake goosed server (in-process, scripted per method)
// ---------------------------------------------------------------------------

/// The scripted ACP server. Lives on its own tokio runtime thread; the test
/// drives it only through the port + the recorded frames.
pub(crate) struct FakeServer {
    /// Unsupported/typo requests seen by the strict protocol oracle. Any
    /// entry fails the owning SpineHarness at drop, even if the core happened
    /// to tolerate the unanswered request.
    violations: Arc<Mutex<Vec<String>>>,
    /// The stamp returned by `_goose/unstable/session/info`; a case may set it
    /// equal to its listed stamp to exercise the fresh-cache fast path.
    pub(crate) info_stamp: Arc<Mutex<String>>,
    /// The `_meta.messageCount` that probe reports — the cache-freshness token's
    /// source. A case moves it to play "another client wrote to this chat".
    pub(crate) info_count: Arc<Mutex<i64>>,
    /// Change the visible count (and synthetic history length) when the next
    /// session/load starts, modelling a write from another ACP connection.
    pub(crate) info_count_on_load: Arc<Mutex<Option<i64>>>,
    /// The run that probe reports as live (`_meta.goose.activeRunId`); `None`
    /// reports an explicit null, which is what goose says when the chat is idle.
    pub(crate) info_run: Arc<Mutex<Option<String>>>,
    /// Extra `session/list` rows after the default one, so a case can list the
    /// chats it opens (every real chat is listed before it is tapped, and the
    /// list's `_meta.messageCount` is what a cold open's cache is stamped with).
    pub(crate) extra_list_rows: Arc<Mutex<Vec<Value>>>,
    /// Every JSON-RPC frame the client sent, in arrival order.
    pub(crate) frames: Arc<Mutex<Vec<Value>>>,
    /// The `X-Secret-Key` upgrade header, if the handshake carried one.
    pub(crate) secret_header: Arc<Mutex<Option<String>>>,
    /// When set, the fake pushes `session_info_update` (with an activeRunId)
    /// + `available_commands_update` notifications right after session/new.
    pub(crate) notify: Arc<std::sync::atomic::AtomicBool>,
    /// When set, `session/prompt` is recorded and left UNANSWERED, so a test can
    /// observe the core sending a SECOND chat's prompt while the first turn is
    /// still in flight (per-session concurrency).
    pub(crate) hold_prompts: Arc<std::sync::atomic::AtomicBool>,
    /// Serve only standard ACP, without Goose unstable methods or metadata.
    pub(crate) plain_acp: Arc<std::sync::atomic::AtomicBool>,
    /// Plain ACP with no session/list or session/load capability.
    pub(crate) plain_acp_no_history: Arc<std::sync::atomic::AtomicBool>,
    /// Plain ACP with session/list but without session/load.
    pub(crate) plain_acp_no_load: Arc<std::sync::atomic::AtomicBool>,
    /// Simulate a Goose-identity endpoint that rejects the capability probe.
    pub(crate) goose_probe_fail: Arc<std::sync::atomic::AtomicBool>,
    /// Honor Grouse tag filters. The default `sess-e2e` row is `dev`; an extra
    /// untagged row provides the nonempty strict subset needed by the probe.
    pub(crate) tag_filtering: Arc<std::sync::atomic::AtomicBool>,
    /// Reject every filtered session/list, modelling an endpoint that does not
    /// implement tag filtering at all.
    pub(crate) fail_tag_filter: Arc<std::sync::atomic::AtomicBool>,
    /// Change to a plain identity starting at this initialize request (1-based).
    /// Zero disables the profile. The server also switches subsequent requests
    /// on that connection to the standard-only oracle.
    pub(crate) plain_after_initialize: Arc<std::sync::atomic::AtomicUsize>,
    /// Number of initialize requests seen by this fake server.
    pub(crate) initialize_seq: Arc<std::sync::atomic::AtomicUsize>,
    /// When set, `session/prompt` emits a run-end `session_info_update` (no
    /// activeRunId) before answering — the server's own post-turn touch that
    /// must not be mistaken for a remote change.
    pub(crate) post_turn_touch: Arc<std::sync::atomic::AtomicBool>,
    /// Fired by a test to close the live WebSocket(s), so the core's reconnect
    /// path (and its `session/load` replay) actually runs.
    pub(crate) drop_now: Arc<tokio::sync::Notify>,
    /// When set, the `session/load` replay stamps its rows with a DIFFERENT
    /// message id — modelling goose, which re-assigns ids on every replay, so a
    /// replay's rows do not match the live rows they restate.
    pub(crate) replay_alt_id: Arc<std::sync::atomic::AtomicBool>,
    /// The live connection's out-of-band push half, so a test can inject a
    /// notification (e.g. a remote `session_info_update` that makes the on-disk
    /// cache stale) without a request to hang it on.
    pub(crate) push: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<Value>>>>,
    /// Per-client push channels, keyed by the `_meta.client` from `session/new`.
    /// A test with TWO Core instances (two client ids) uses this to push a
    /// notification to ONE of them — e.g. a remote `session_info_update` that
    /// only client A should see — while client B stays silent. The legacy
    /// `push` field above is overwritten by every new connection; this map is
    /// not, so per-connection routing survives multiple simultaneous clients.
    pub(crate) connections: Arc<Mutex<HashMap<String, tokio::sync::mpsc::UnboundedSender<Value>>>>,
    /// Connection-order routes for plain ACP, where session/new deliberately
    /// has no `_meta.client` with which to name a connection.
    pub(crate) connection_order: Arc<Mutex<Vec<tokio::sync::mpsc::UnboundedSender<Value>>>>,
    /// When set, `session/prompt` on the MAIN session also emits a thinking
    /// chunk and a tool call — a turn with a run for the summarizer to label.
    pub(crate) tool_turn: Arc<std::sync::atomic::AtomicBool>,
    /// The text of the last prompt sent. `session/load` replays it as a
    /// `user_message_chunk` — the ONLY place a prompt reaches the client, since
    /// goose never echoes it live.
    pub(crate) last_prompt: Arc<Mutex<String>>,
    /// When set, `session/load` answers with a JSON-RPC error (a stale/archived
    /// session) instead of replaying. Drives the "an open failure must report,
    /// never silently become a new session" coverage (grouse#19).
    pub(crate) fail_load: Arc<std::sync::atomic::AtomicBool>,
    /// Reject session/delete while leaving the rest of the endpoint usable.
    pub(crate) fail_delete: Arc<std::sync::atomic::AtomicBool>,
    /// Answer a load successfully without replaying any content rows. Used to
    /// prove an ambiguous empty replay cannot certify stale paint.
    pub(crate) empty_load: Arc<std::sync::atomic::AtomicBool>,
    /// When set, `session/load` streams its replay rows and then WAITS for
    /// `release_load` before replying — the window in which the core must
    /// ingest the replay silently (grouse#18).
    pub(crate) gate_load: Arc<std::sync::atomic::AtomicBool>,
    /// Set when a gated replay has streamed its rows and is waiting for the
    /// reply, so cancellation tests can synchronize without a sleep.
    pub(crate) gate_load_started: Arc<std::sync::atomic::AtomicBool>,
    /// A synthetic conversation of this many messages, served by `session/load`
    /// with `_meta.replayTail` honoured and `_meta.replaySkipped` reported —
    /// the two things reverse loading is built on (docs/TRANSCRIPT_MODEL.md).
    /// `0` = off (the small canned replay below).
    pub(crate) history: Arc<Mutex<usize>>,
    pub(crate) release_load: Arc<tokio::sync::Notify>,
    /// When set, `session/list` answers in TWO pages with a `nextCursor` between
    /// them, the way goose does past 50 sessions — the shape a client that never
    /// followed the cursor silently truncated (2026-11-08: the Media project
    /// showed one chat where it used to show five).
    pub(crate) page_lists: Arc<std::sync::atomic::AtomicBool>,
    /// Fail the second page of a paged `session/list` walk.
    pub(crate) fail_list_page: Arc<std::sync::atomic::AtomicBool>,
    /// Hold the FIRST `initialize` until `release_initialize` fires, so a test
    /// can start a handshake, supersede it with a newer connect, and then let
    /// the stale handshake continue.
    pub(crate) hold_first_initialize: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) release_initialize: Arc<tokio::sync::Notify>,
    /// Add a session whose listed message time matches a cached stamp — the
    /// fresh-cache baseline a verification probe must be able to refute.
    pub(crate) fresh_session_row: Arc<std::sync::atomic::AtomicBool>,
    /// `_goose/unstable/config/read` keys that are UNSET on this server: the
    /// reply is `{"value": null}` instead of the default `value-<key>` echo.
    /// Tests that want the "no operator pin" path mark the GROUSE_LABEL_* keys.
    pub(crate) config_absent: Arc<Mutex<Vec<String>>>,
    /// An optional typed ACP option appended to session/new and session/load
    /// config replies. Tests use this to seed booleans without changing the
    /// default string/select fixture used by the existing spine tests.
    pub(crate) boolean_config: Arc<Mutex<Option<Value>>>,
    /// A per-turn counter so the scripted tool call gets a fresh id each turn
    /// (`tc-1`, `tc-2`, …) — a second turn must not collide with the first.
    pub(crate) tool_call_seq: Arc<std::sync::atomic::AtomicU64>,
    /// Prompt sequence used to give each streamed turn its own message id.
    pub(crate) prompt_seq: Arc<std::sync::atomic::AtomicU64>,
    /// Persist each prompt as a user + agent turn in the fake server's state.
    pub(crate) persist_prompts: Arc<std::sync::atomic::AtomicBool>,
    /// The title of the scripted tool call in a `tool_turn` (default
    /// `kagi_search_fetch`; tests that need a reviewable tool set `shell`).
    pub(crate) tool_title: Arc<Mutex<String>>,
}

impl FakeServer {
    /// Bind on 127.0.0.1:0 and spawn the accept+serve loop. Returns when the
    /// listener is bound (the port is delivered through `port_tx`).
    pub(crate) fn spawn(
        port_tx: mpsc::Sender<u16>,
        violations: Arc<Mutex<Vec<String>>>,
    ) -> Arc<Self> {
        let server = Arc::new(Self {
            violations,
            frames: Arc::new(Mutex::new(Vec::new())),
            secret_header: Arc::new(Mutex::new(None)),
            notify: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hold_prompts: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            plain_acp: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            plain_acp_no_history: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            plain_acp_no_load: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            goose_probe_fail: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tag_filtering: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_tag_filter: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            plain_after_initialize: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            initialize_seq: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            post_turn_touch: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            drop_now: Arc::new(tokio::sync::Notify::new()),
            replay_alt_id: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            info_stamp: Arc::new(Mutex::new("2026-08-12T13:00:00.000Z".to_string())),
            info_count: Arc::new(Mutex::new(3)),
            info_count_on_load: Arc::new(Mutex::new(None)),
            info_run: Arc::new(Mutex::new(None)),
            extra_list_rows: Arc::new(Mutex::new(Vec::new())),
            push: Arc::new(Mutex::new(None)),
            connections: Arc::new(Mutex::new(HashMap::new())),
            connection_order: Arc::new(Mutex::new(Vec::new())),
            tool_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_prompt: Arc::new(Mutex::new(String::new())),
            fail_load: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_delete: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            empty_load: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            gate_load: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            gate_load_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            history: Arc::new(Mutex::new(0)),
            release_load: Arc::new(tokio::sync::Notify::new()),
            page_lists: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_list_page: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hold_first_initialize: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            release_initialize: Arc::new(tokio::sync::Notify::new()),
            fresh_session_row: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            config_absent: Arc::new(Mutex::new(Vec::new())),
            boolean_config: Arc::new(Mutex::new(None)),
            tool_call_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            prompt_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            persist_prompts: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tool_title: Arc::new(Mutex::new("kagi_search_fetch".to_string())),
        });
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fake server runtime");
        let for_thread = server.clone();
        std::thread::spawn(move || {
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .expect("bind fake server");
                let port = listener.local_addr().expect("fake server addr").port();
                let _ = port_tx.send(port);
                // Accept repeatedly: open_session / reconnect each bring a new
                // WebSocket; each is served on its own task.
                loop {
                    let (stream, _peer) = listener.accept().await.expect("fake server accept");
                    let server = for_thread.clone();
                    tokio::spawn(async move { serve_connection(server, stream).await });
                }
            });
        });
        server
    }

    /// Make `_goose/unstable/config/read` report these keys as unset.
    #[allow(dead_code)] // used by the spine integration target
    pub(crate) fn config_absent(&self, keys: &[&str]) {
        let mut absent = self.config_absent.lock();
        absent.extend(keys.iter().map(|key| key.to_string()));
    }

    pub(crate) fn frames_for(&self, method: &str) -> Vec<Value> {
        self.frames
            .lock()
            .iter()
            .filter(|frame| frame.get("method").and_then(Value::as_str) == Some(method))
            .cloned()
            .collect()
    }

    #[allow(dead_code)] // used by the plain_acp integration target
    pub(crate) fn set_plain_acp(&self, enabled: bool) {
        self.plain_acp
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    #[allow(dead_code)] // used by the plain_acp integration target
    pub(crate) fn set_plain_acp_no_history(&self, enabled: bool) {
        self.plain_acp_no_history
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    #[allow(dead_code)] // used by the plain_acp integration target
    pub(crate) fn set_plain_acp_no_load(&self, enabled: bool) {
        self.plain_acp_no_load
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    #[allow(dead_code)] // used by the plain_acp integration target
    pub(crate) fn set_fail_delete(&self, enabled: bool) {
        self.fail_delete
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    #[allow(dead_code)] // used by the plain_acp integration target
    pub(crate) fn set_goose_probe_fail(&self, enabled: bool) {
        self.goose_probe_fail
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    /// Enable a real filtered-list oracle with one dev row and one ordinary
    /// row. This lets a test prove tag support instead of assuming Goose identity
    /// is sufficient.
    #[allow(dead_code)] // used by the spine integration target
    pub(crate) fn enable_tag_filtering(&self) {
        self.tag_filtering
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *self.extra_list_rows.lock() = vec![json!({
            "sessionId": "sess-chat",
            "title": "Ordinary chat",
            "updatedAt": "2026-08-11T00:00:00.000Z",
            "cwd": "/tmp",
            "_meta": { "messageCount": 1 }
        })];
    }

    #[allow(dead_code)] // used by the two_cores integration target
    pub(crate) fn set_persist_prompts(&self, enabled: bool) {
        self.persist_prompts
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    /// Close every live connection, so the core's reconnect path runs.
    #[allow(dead_code)] // used by the spine integration target
    pub(crate) fn drop_connections(&self) {
        self.drop_now.notify_one();
    }

    /// Push a notification to the live connection, out of band.
    #[allow(dead_code)] // used by the spine integration target
    pub(crate) fn push_notification(&self, value: Value) {
        if let Some(tx) = self.push.lock().as_ref() {
            let _ = tx.send(value);
        }
    }

    /// Push a notification to the connection that created its session with the
    /// given `_meta.client` id. Used by the two-client regression test to
    /// simulate goose broadcasting a remote `session_info_update` to client A
    /// only, while client B (on the same session) stays silent — the server
    /// does not echo a client's own write back to that client.
    #[allow(dead_code)] // used by the two_cores integration target
    pub(crate) fn push_notification_to(&self, client_id: &str, value: Value) {
        if let Some(tx) = self.connections.lock().get(client_id) {
            let _ = tx.send(value);
        }
    }

    /// Route to a connection by accept order. This is the plain-ACP equivalent
    /// of the client-id route above and makes a missed notification visible in
    /// the test instead of silently pushing into the void.
    #[allow(dead_code)] // used by the plain two-client integration target
    pub(crate) fn push_notification_to_connection(&self, index: usize, value: Value) {
        let tx = self.connection_order.lock().get(index).cloned();
        if let Some(tx) = tx {
            let _ = tx.send(value);
        } else {
            panic!("no fake connection at index {index}");
        }
    }
}

/// Default provider/model options plus the test's optional typed boolean.
fn session_config_options(server: &FakeServer) -> Vec<Value> {
    let mut options = vec![
        json!({ "id": "provider", "name": "Provider", "currentValue": "openai" }),
        json!({
            "id": "model", "name": "Model", "currentValue": "m-a",
            "options": [
                { "value": "m-a", "name": "A" },
                { "value": "m-b", "name": "B" }
            ]
        }),
    ];
    if let Some(option) = server.boolean_config.lock().as_ref() {
        options.push(option.clone());
    }
    options
}

/// The strict method/param table. Anything else is a PROTOCOL FAILURE, not
/// an innocuous empty reply: a misspelled method used to get `{}` and pass.
pub(crate) fn check_request(
    method: &str,
    params: &Value,
    plain_acp: bool,
) -> Result<(), String> {
    let required: &[&str] = match method {
        "initialize" => &["protocolVersion", "clientCapabilities"],
        "session/list" => if plain_acp { &[] } else { &["_meta"] },
        "session/new" => if plain_acp {
            &["cwd", "mcpServers"]
        } else {
            &["cwd", "mcpServers", "_meta"]
        },
        "session/load" => &["sessionId", "cwd", "mcpServers"],
        "session/prompt" => &["sessionId", "prompt"],
        "session/cancel" => &["sessionId"],
        "session/delete" => &["sessionId"],
        "$/cancel_request" => &["requestId"],
        "session/set_config_option" => &["sessionId", "configId", "value"],
        "session/set_mode" => &["sessionId", "modeId"],
        "_goose/unstable/session/info" => &["sessionId"],
        "_goose/unstable/session/conversation/truncate" => &["sessionId", "truncateFrom"],
        "_goose/unstable/config/read-all" => &[],
        "_goose/unstable/config/read" => &["key", "isSecret"],
        "_goose/unstable/config/upsert" => &["key", "value", "isSecret"],
        "_goose/unstable/config/remove" => &["key", "isSecret"],
        other => return Err(format!("unknown RPC method {other:?} — script it in the fake")),
    };
    for key in required {
        if params.get(*key).is_none() {
            return Err(format!(
                "{method}: missing required param {key:?} (a misspelling is silently dropped by goose); params={params}"
            ));
        }
    }
    Ok(())
}

pub(crate) fn record_violation(
    violations: &Mutex<Vec<String>>,
    method: &str,
    params: &Value,
    reason: &str,
) {
    violations
        .lock()
        .push(format!("{method} {params}: {reason}"));
}

#[allow(clippy::result_large_err)] // tungstenite mandates the large ErrorResponse here
async fn serve_connection(server: Arc<FakeServer>, stream: tokio::net::TcpStream) {
    let secret = server.secret_header.clone();
    let ws = async_tungstenite::tokio::accept_hdr_async(
        stream,
        move |req: &Request, res: Response| {
            let header = req
                .headers()
                .get("X-Secret-Key")
                .and_then(|value| value.to_str().ok())
                .map(|value| value.to_string());
            *secret.lock() = header;
            Ok::<_, ErrorResponse>(res)
        },
    )
    .await
    .expect("fake server ws handshake");

    let (push_tx, mut push_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    *server.push.lock() = Some(push_tx.clone());
    server.connection_order.lock().push(push_tx.clone());
    let (mut tx, mut rx) = ws.split();
    loop {
        let next = tokio::select! {
            _ = server.drop_now.notified() => break,
            Some(pushed) = push_rx.recv() => {
                let _ = tx.send(WsMessage::Text(pushed.to_string().into())).await;
                continue;
            }
            msg = rx.next() => msg,
        };
        let Some(Ok(message)) = next else { break };
        let WsMessage::Text(text) = message else {
            continue;
        };
        let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else {
            continue;
        };
        server.frames.lock().push(frame.clone());
        // A JSON-RPC response to a server->client request has an id but no
        // method. Record it for the test, but never run the request oracle on it.
        let Some(method) = frame
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let id = frame.get("id").cloned();
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        // Register this connection's push channel under the client id it
        // announced in `session/new`, so a test can push a notification to
        // ONE specific client (the two-client sync regression). The hidden
        // summarizer session also sends `session/new` with `_meta.hidden`;
        // it shares this connection's channel, which is fine — it is the
        // same wire.
        if method == "session/new" {
            if let Some(client) = params.pointer("/_meta/client").and_then(Value::as_str) {
                server
                    .connections
                    .lock()
                    .insert(client.to_string(), push_tx.clone());
            }
        }
        let mut plain_acp = server.plain_acp.load(std::sync::atomic::Ordering::SeqCst);
        if method == "initialize" {
            let sequence = server
                .initialize_seq
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            let plain_from = server
                .plain_after_initialize
                .load(std::sync::atomic::Ordering::SeqCst);
            if plain_from != 0 && sequence >= plain_from {
                // The identity changed on this initialize. Later requests on
                // this connection must be checked as plain ACP too.
                plain_acp = true;
                server
                    .plain_acp
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }

        if plain_acp && method.starts_with("_goose/") {
            record_violation(
                &server.violations,
                &method,
                &params,
                "plain ACP endpoint must not receive Goose RPCs",
            );
            if let Some(reply_id) = id.clone() {
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": reply_id,
                    "error": {"code": -32601, "message": "method not found"}
                });
                let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
            }
            continue;
        }

        // Strict oracle for requests AND notifications (session/cancel is a
        // notification). A detached server task cannot fail the test by
        // panicking, so the harness asserts the violation list at drop.
        // A Goose-identified endpoint whose probe failed has negotiated the
        // standard shape too; keep response scripting in `plain_acp`, but apply
        // the portable parameter oracle to that downgrade as well.
        let oracle_plain = plain_acp
            || server
                .goose_probe_fail
                .load(std::sync::atomic::Ordering::SeqCst);
        if let Err(reason) = check_request(&method, &params, oracle_plain) {
            record_violation(&server.violations, &method, &params, &reason);
            continue;
        }
        let goose_only_meta = (method == "session/list"
            && (params.pointer("/_meta/tags").is_some()
                || params.pointer("/_meta/types").is_some()))
            || (method == "session/load" && params.pointer("/_meta/replayTail").is_some());
        if oracle_plain && goose_only_meta {
            record_violation(
                &server.violations,
                &method,
                &params,
                "plain ACP endpoint does not support Goose list tags or replayTail",
            );
            if let Some(reply_id) = id.clone() {
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": reply_id,
                    "error": {"code": -32601, "message": "Goose metadata not supported"}
                });
                let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
            }
            continue;
        }

        // Notifications (no id): validated above, then recorded and never replied to.
        let Some(id) = id else { continue };

        if method == "session/list"
            && server.fail_list_page.load(std::sync::atomic::Ordering::SeqCst)
            && params.get("cursor").and_then(Value::as_str) == Some("page-2")
        {
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32602, "message": "second page failed"}
            });
            let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
            continue;
        }

        if method == "session/list"
            && server.fail_tag_filter.load(std::sync::atomic::Ordering::SeqCst)
            && params.pointer("/_meta/tags").is_some()
        {
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "tag filters are not supported"}
            });
            let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
            continue;
        }

        if method == "_goose/unstable/config/read-all"
            && server
                .goose_probe_fail
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "method not found"}
            });
            let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
            continue;
        }

        let result = match method.as_str() {
            "initialize" => {
                if server
                    .hold_first_initialize
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    server.release_initialize.notified().await;
                }
                if plain_acp {
                    // A plain ACP server: no agent identity or goose `_meta`.
                    // Tests can independently remove list/load capabilities.
                    if server
                        .plain_acp_no_history
                        .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        json!({ "protocolVersion": 1 })
                    } else {
                        json!({
                            "protocolVersion": 1,
                            "agentCapabilities": {
                                "loadSession": !server
                                    .plain_acp_no_load
                                    .load(std::sync::atomic::Ordering::SeqCst),
                                "sessionCapabilities": { "list": {} }
                            }
                        })
                    }
                } else {
                    // A goose server advertises itself by name.
                    json!({
                        "protocolVersion": 1,
                        "agentInfo": { "name": "goose", "version": "1.64.0" },
                        "agentCapabilities": {
                            "loadSession": true,
                            "sessionCapabilities": {
                                "list": {}, "delete": {}, "resume": {}, "close": {}
                            }
                        }
                    })
                }
            }
            "session/list" if plain_acp => {
                let mut rows = vec![json!({
                    "sessionId": "sess-e2e",
                    "title": "E2E Chat",
                    "updatedAt": "2026-08-12T00:00:00.000Z",
                    "cwd": "/tmp"
                })];
                rows.extend(server.extra_list_rows.lock().iter().cloned());
                json!({ "sessions": rows })
            }
            "session/list" if server.fresh_session_row.load(std::sync::atomic::Ordering::SeqCst) => {
                json!({
                    "sessions": [{
                        "sessionId": "sess-fresh",
                        "title": "Fresh baseline",
                        "cwd": "/tmp",
                        // Cache stamp below matches this value byte-for-byte.
                        "_meta": {
                            "lastMessageAt": "2026-08-12T06:00:00Z",
                            "messageCount": 2
                        }
                    }]
                })
            }
            "session/new" if plain_acp => {
                json!({ "sessionId": "sess-e2e", "configOptions": [] })
            }
            // The core's hidden summarizer session (issue #13) asks with
            // `_meta.hidden`; give it an id of its own so its turn is
            // distinguishable from a chat's.
            "session/new" if params.pointer("/_meta/hidden").and_then(Value::as_bool) == Some(true) => {
                json!({ "sessionId": "sess-sum", "configOptions": [] })
            }
            "session/new" => {
                if !plain_acp && server.notify.load(std::sync::atomic::Ordering::SeqCst) {
                    // session/new params carry no sessionId; the fake's reply
                    // is fixed to sess-e2e, so the notifications use that.
                    let session = "sess-e2e";
                    let run = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": "session_info_update",
                                "title": "E2E Chat",
                                "updated_at": "2026-08-12T00:00:00.000Z",
                                "_meta": { "goose": { "activeRunId": "run-abc" } }
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(run.to_string().into())).await;
                    let commands = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": "available_commands_update",
                                "availableCommands": [
                                    { "name": "/compact", "description": "compact the conversation" },
                                    { "name": "/undo", "description": "undo the last turn",
                                      "input": { "hint": "message to undo" } }
                                ]
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(commands.to_string().into())).await;
                }
                json!({
                    "sessionId": "sess-e2e",
                    "configOptions": session_config_options(&server)
                })
            }
            "session/list" => {
                if server.page_lists.load(std::sync::atomic::Ordering::SeqCst) {
                    // Page 2 is asked for with the cursor page 1 handed out; a client
                    // that ignores `nextCursor` never sends that request at all.
                    let cursor = params.get("cursor").and_then(Value::as_str).unwrap_or("");
                    if cursor == "page-2" {
                        json!({
                            "sessions": [{
                                "sessionId": "sess-old",
                                "title": "Movies",
                                "updatedAt": "2026-01-01T00:00:00.000Z",
                                "cwd": "/tmp",
                                "_meta": { "messageCount": 4 }
                            }]
                        })
                    } else {
                        json!({
                            "sessions": [{
                                "sessionId": "sess-e2e",
                                "title": "E2E Chat",
                                "updatedAt": "2026-08-12T00:00:00.000Z",
                                "cwd": "/tmp",
                                "_meta": { "messageCount": 1, "lastMessageSnippet": "hi from the list" }
                            }],
                            "nextCursor": "page-2"
                        })
                    }
                } else {
                    let mut rows = vec![json!({
                        "sessionId": "sess-e2e",
                        "title": "E2E Chat",
                        "updatedAt": "2026-08-12T00:00:00.000Z",
                        "cwd": "/tmp",
                        "_meta": { "messageCount": 1, "lastMessageSnippet": "hi from the list" }
                    })];
                    rows.extend(server.extra_list_rows.lock().iter().cloned());
                    if server
                        .tag_filtering
                        .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        if let Some(mode) = params
                            .pointer("/_meta/tags/grouse.mode")
                            .and_then(Value::as_str)
                        {
                            rows.retain(|row| {
                                let row_mode = if row
                                    .get("sessionId")
                                    .and_then(Value::as_str)
                                    == Some("sess-e2e")
                                {
                                    "dev"
                                } else {
                                    row.pointer("/_meta/tags/grouse.mode")
                                        .and_then(Value::as_str)
                                        .unwrap_or("chat")
                                };
                                row_mode == mode
                            });
                        }
                    }
                    json!({ "sessions": rows })
                }
            }
            "session/load" => {
                let session = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(count) = server.info_count_on_load.lock().take() {
                    *server.info_count.lock() = count;
                    *server.history.lock() = count.max(0) as usize;
                }
                let empty = server
                    .empty_load
                    .swap(false, std::sync::atomic::Ordering::SeqCst);
                let history = if empty { 0 } else { *server.history.lock() };
                if history > 0 {
                    // A synthetic conversation served the way goose serves one:
                    // only the trailing `_meta.replayTail` messages are replayed,
                    // and the count it withheld comes back as
                    // `_meta.replaySkipped` (verified against a live serve).
                    let tail = if plain_acp {
                        history
                    } else {
                        params
                            .get("_meta")
                            .and_then(|meta| meta.get("replayTail"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as usize
                    };
                    let skip = if plain_acp {
                        0
                    } else {
                        history.saturating_sub(tail)
                    };
                    for i in skip..history {
                        let frame = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "sessionId": session,
                                "update": {
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": { "type": "text", "text": format!("history row {i}") },
                                    "messageId": format!("h{i}")
                                }
                            }
                        });
                        let _ = tx.send(WsMessage::Text(frame.to_string().into())).await;
                    }
                    let mut reply = json!({
                        "sessionId": session,
                        "configOptions": session_config_options(&server)
                    });
                    if skip > 0 && !plain_acp {
                        reply["_meta"] = json!({ "replaySkipped": skip });
                    }
                    reply
                } else {
                let mid = if server.replay_alt_id.load(std::sync::atomic::Ordering::SeqCst) {
                    "r-2"
                } else {
                    "r-1"
                };
                // A replay DOES carry the prompts that were sent: the server
                // stores them even though it never echoed them live.
                let prompt = server.last_prompt.lock().clone();
                let mut rows: Vec<(&str, String, &str)> = Vec::new();
                if !prompt.is_empty() {
                    rows.push(("user_message_chunk", prompt, "u-1"));
                }
                rows.push(("agent_message_chunk", "replayed line one".to_string(), mid));
                rows.push(("agent_message_chunk", " and two".to_string(), mid));
                if !empty {
                for (tag, text, message_id) in rows {
                    let frame = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": tag,
                                "content": { "type": "text", "text": text },
                                "messageId": message_id
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(frame.to_string().into())).await;
                }
                // The replay's own session_info_update carries the CURRENT
                // updatedAt — what the fresh cache must be stamped with.
                let info = json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": session,
                        "update": {
                            "sessionUpdate": "session_info_update",
                            "title": "Replayed",
                            // camelCase: the schema's rename_all makes this updatedAt.
                            "updatedAt": "2026-08-12T12:00:00.000Z"
                        }
                    }
                });
                let _ = tx.send(WsMessage::Text(info.to_string().into())).await;
                // Test hook: hold the reply open after the rows are on the wire,
                // so a test can assert the client saw NOTHING while the replay
                // was being ingested (grouse#18).
                if server.gate_load.load(std::sync::atomic::Ordering::SeqCst) {
                    server
                        .gate_load_started
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    server.release_load.notified().await;
                }
                }
                json!({
                    "sessionId": session,
                        "configOptions": session_config_options(&server)
                })
                }
            }
            // The summarizer's own turn: answer with the numbered labels the
            // core parses (issue #13).
            "session/prompt"
                if params.get("sessionId").and_then(Value::as_str) == Some("sess-sum") =>
            {
                let frame = json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "sess-sum",
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": { "type": "text", "text": "1. Checking the charging issue" },
                            "messageId": "sum-1"
                        }
                    }
                });
                let _ = tx.send(WsMessage::Text(frame.to_string().into())).await;
                json!({ "stopReason": "end_turn" })
            }
            "session/prompt" if server.hold_prompts.load(std::sync::atomic::Ordering::SeqCst) => {
                // The frame is already recorded. Leave the request unanswered:
                // the concurrency test asserts a SECOND chat's prompt goes out
                // while this turn is still in flight.
                continue;
            }
            "session/prompt" => {
                // Stream the turn BEFORE the reply: two chunks of one agent
                // message (same messageId -> one bubble), then end.
                //
                // NOTE: no `user_message_chunk`. Real goose does NOT echo the
                // prompt — a user chunk for a prompt we sent never crosses the
                // wire (verified against a live serve); it appears only in a
                // later `session/load` replay. The harness echoed it for a long
                // time, which is exactly why the missing local echo went
                // unnoticed: every test saw a user row the real server never
                // sends.
                let session = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let prompt_text = params
                    .pointer("/prompt/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if server
                    .persist_prompts
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    // Model the server persisting both sides of the turn before
                    // it streams the response. Other clients can then observe a
                    // real server-owned write instead of a test-only counter edit.
                    *server.history.lock() += 2;
                    *server.info_count.lock() += 2;
                    for row in server.extra_list_rows.lock().iter_mut() {
                        if row.get("sessionId").and_then(Value::as_str) == Some(session.as_str()) {
                            row["_meta"]["messageCount"] = json!(*server.info_count.lock());
                            row["updatedAt"] = json!("2026-08-12T16:00:00.000Z");
                        }
                    }
                }
                *server.last_prompt.lock() = prompt_text.clone();
                let turn = server
                    .prompt_seq
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                let message_id = format!("m-{turn}");
                for (tag, text, message_id) in [
                    // The reply is derived from the prompt on the wire: a
                    // misspelled `prompt` param fails the oracle above rather
                    // than producing a canned "hello" answer.
                    (
                        "agent_message_chunk",
                        format!("{prompt_text} from fake goose"),
                        message_id.clone(),
                    ),
                    ("agent_message_chunk", " and more".to_string(), message_id),
                ] {
                    let frame = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": tag,
                                "content": { "type": "text", "text": text },
                                "messageId": message_id
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(frame.to_string().into())).await;
                }
                // A turn with a tool run: the thinking that precedes it becomes
                // the run's framing, which the summarizer then rewrites (#13).
                if server.tool_turn.load(std::sync::atomic::Ordering::SeqCst) {
                    let tool_call = server
                        .tool_call_seq
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                        + 1;
                    let thought = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": "agent_thought_chunk",
                                "content": { "type": "text", "text": "Let me look up the charging issue." }
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(thought.to_string().into())).await;
                    let call = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": "tool_call",
                                "toolCallId": format!("tc-{tool_call}"),
                                "title": server.tool_title.lock().clone(),
                                "rawInput": { "query": "fairphone charging" }
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(call.to_string().into())).await;
                }
                if server
                    .post_turn_touch
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    // The server's run-end touch: an updatedAt with no
                    // activeRunId. Sent BEFORE the prompt reply, so its 1.5s
                    // resync debounce lands after on_prompt_done clears
                    // `prompting` — the race that used to replay our own turn.
                    let touch = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": session,
                            "update": {
                                "sessionUpdate": "session_info_update",
                                "updatedAt": "2026-08-12T14:00:00.000Z"
                            }
                        }
                    });
                    let _ = tx.send(WsMessage::Text(touch.to_string().into())).await;
                }
                json!({ "stopReason": "end_turn" })
            }
            "_goose/unstable/session/info" => json!({
                "sessionId": params.get("sessionId").cloned().unwrap_or(Value::Null),
                "session": {
                    "sessionId": params.get("sessionId").cloned().unwrap_or(Value::Null),
                    "cwd": "/tmp",
                    "updatedAt": server.info_stamp.lock().clone(),
                    "_meta": {
                        "messageCount": *server.info_count.lock(),
                        "goose": { "activeRunId": server.info_run.lock().clone() }
                    }
                }
            }),
            // goose's real shape for a select set: the CURRENT list with the
            // chosen value, and (as on the typed notification) no per-option
            // choices for the changed entry. Derived from the REQUEST, so a
            // typo in configId/value cannot hide behind a canned answer.
            "session/set_config_option" => {
                let id = params.get("configId").and_then(Value::as_str).unwrap_or("");
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                let mut option = json!({ "id": id, "name": id, "currentValue": value });
                if let Some(kind) = params.get("type") {
                    option["type"] = kind.clone();
                }
                json!({ "configOptions": [option] })
            }
            "session/set_mode" => json!({
                "modeId": params.get("modeId").cloned().unwrap_or(Value::Null)
            }),
            "session/delete" => json!({}),
            "_goose/unstable/session/conversation/truncate" => json!({}),
            // Goose's ConfigReadAllResponse: a HashMap of NON-SECRET values. Key
            // order is deliberately not the wire's — the shim must sort before
            // emitting so the UI paints deterministically.
            "_goose/unstable/config/read-all" => json!({
                "config": {
                    "max_turns": 200,
                    "GOOSE_MODE": "auto",
                    "verbose": true
                }
            }),
            // Derived from the REQUEST: a typo in key/isSecret cannot hide behind
            // a canned answer, and the test can tell which key was emitted.
            "_goose/unstable/config/read" => {
                let key = params.get("key").and_then(Value::as_str).unwrap_or("");
                let secret = params.get("isSecret").and_then(Value::as_bool).unwrap_or(false);
                if server.config_absent.lock().iter().any(|absent| absent == key) {
                    json!({ "value": null })
                } else {
                    json!({"value": if secret { format!("secret-{key}") } else { format!("value-{key}") }})
                }
            }
            "_goose/unstable/config/upsert" | "_goose/unstable/config/remove" => json!({}),
            // The oracle above already rejected this; keep the arm explicit so
            // a future refactor cannot quietly reinstate `{}` for typos.
            other => {
                record_violation(
                    &server.violations,
                    other,
                    &params,
                    "unhandled method (the fake must script it)",
                );
                continue;
            }
        };
        let reply = if (server.fail_load.load(std::sync::atomic::Ordering::SeqCst)
            && method == "session/load")
            || (server.fail_delete.load(std::sync::atomic::Ordering::SeqCst)
                && method == "session/delete")
        {
            // A stale/archived session: goose answers session/load with an
            // error. The core must REPORT this, never substitute a session
            // (grouse#19).
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32602, "message": "session not found" }
            })
        } else {
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        };
        let _ = tx.send(WsMessage::Text(reply.to_string().into())).await;
    }
}

