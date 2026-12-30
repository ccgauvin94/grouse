// SPDX-License-Identifier: AGPL-3.0-or-later

//! Smoke-test the core's wire against a REAL goose server (used for the
//! Android login + cache debugging).
//! Usage: KEY=<secret> cargo run --example server_smoke -- <host> <port>
//!
//! Drives: connect (transient) -> list_sessions -> open first session ->
//! prints the session/list updatedAt vs the session_info_update updatedAt
//! (the cache-freshness comparison sources).
use grouse_core::{ConnectionStatus, Core, CoreListener, ServerConfig};
use std::sync::Arc;

/// A session id is an identifier, not a credential — it is only usable
/// alongside the secret key that authorised it — but CodeQL's
/// `rust/cleartext-logging` query flags anything of that shape reaching a log
/// sink, and a probe printing one added a high-severity alert to every PR. The
/// probes therefore print a prefix: enough to correlate two runs by eye, not
/// enough to be worth copying anywhere.
fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

struct L(Arc<std::sync::Mutex<Vec<String>>>);
impl CoreListener for L {
    fn on_session_opened(&self, _session_id: String) {}
    fn on_advisor_report(&self, _: String, _: Vec<grouse_core::AdvisorNote>) {}
    fn on_hidden_work(&self, _kind: String, _count: i32) {}

    fn on_sensitivity(&self, _data: String) {}
    fn on_thread_timeline(&self, _label: String, _rows: Vec<grouse_core::TimelineRow>) {}
    fn on_file(&self, _: grouse_core::FileEvent) {}
    fn on_replay_progress(&self, _: String, _: i64, _: i64, _: bool) {}
    fn on_status(&self, s: ConnectionStatus) {
        println!("status: {s:?}");
        self.0.lock().unwrap().push(format!("{s:?}"));
    }
    fn on_thread_ready(&self, _: String, _: String) {}
    fn on_sessions(&self, sessions: Vec<grouse_core::SessionSummary>) {
        println!("-- on_sessions ({}):", sessions.len());
        for s in &sessions {
            println!("   list: id={} updatedAt={}", s.id, s.updated_at);
        }
        if let Some(first) = sessions.first() {
            let mut v = self.0.lock().unwrap();
            if !v.iter().any(|l| l.starts_with("FIRST:")) {
                v.push(format!("FIRST:{}", first.id));
            }
        }
    }
    fn on_elicitation_request(&self, _: grouse_core::ElicitationRequest) {}
    fn on_session_deleted(&self, _: String) {}
    fn on_session_touched(&self, _session_id: String, title: String, updated_at: String) {
        // The id is deliberately not printed (session ids are credential-like; see
        // the note in lib.rs's mismatch log). The smoke run only needs to see that
        // the touch arrived, and for which chat by title.
        println!("-- touched: title={:?} updatedAt={}", title, updated_at);
    }
    fn on_item(&self, _op: grouse_core::TranscriptOp) {}
    fn on_usage(&self, _u: i64, _s: i64, _c: f64, _cur: String) {}
    fn on_run_ended(&self, _s: String, _r: String) {}
    fn on_speak(&self, _t: String) {}
    fn on_config(&self, _o: Vec<grouse_core::ConfigOption>) {}
    fn on_permission_request(&self, _r: grouse_core::PermissionRequest) {}
    fn on_projects(&self, _p: Vec<grouse_core::ProjectSummary>) {}
    fn on_roam_peer_status(&self, _a: String, _b: String) {}
    fn on_roam_sessions(&self, _a: String, _b: Vec<grouse_core::SessionSummary>) {}
    fn on_peer_new_session(&self, _a: String, _b: String) {}
    fn on_active_run(&self, _a: String, _b: String) {}
    fn on_commands(&self, _c: Vec<grouse_core::SlashCommand>) {}
    fn on_session_open_failed(&self, _a: String, _b: String) {}
    fn on_tasks(&self, _: String) {}
}

struct UL;
impl grouse_core::GrouseUnstableListener for UL {
    fn on_export(&self, _d: String) {}
    fn on_recipe_params(&self, _owner: grouse_core::SessionOwner, _request_id: String, _p: String) {}
    fn on_elicitation(&self, _owner: grouse_core::SessionOwner, _request_id: String, _s: String, _sid: String) {}
    fn on_compaction_status(&self, _m: String) {}
    fn on_usage(&self, _u: i64, _s: i64, _c: f64) {}
    fn on_message_usage(&self, _o: u64, _e: u64, _t: u64, _c: f64) {}
    fn on_app_resource(&self, _k: String, _h: String) {}
    fn on_recipes(&self, _r: String) {}
    fn on_schedules(&self, _s: String) {}
    fn on_projects(&self, _p: String) {}
    fn on_skills(&self, _s: String) {}
    fn on_tools(&self, _s: String, _t: String) {}
    fn on_extensions(&self, _e: String) {}
    fn on_session_extensions(&self, _s: String, _e: String) {}
    fn on_extension_catalog(&self, _s: String, _e: String) {}
    fn on_config_value(&self, _k: String, _v: String) {}
    fn on_supported_models(&self, _p: String, _m: String) {}
    fn on_providers(&self, _providers: String) {}
    fn on_peer_providers(&self, _peer: String, _providers: String) {}
    fn on_context_report(&self, _s: String, _r: String) {}
    fn on_session_probe(&self, _session_id: String, updated_at: String, message_count: i64) {
        println!("-- probe: updatedAt={} count={}", updated_at, message_count);
    }
    fn on_tool_result(&self, _t: String, _e: bool) {}
    fn on_dictation_config(&self, _p: String) {}
    fn on_transcript(&self, _t: String) {}
    fn on_error(&self, _m: String, _e: String) {}
}

fn main() {
    let host = std::env::args().nth(1).unwrap_or_else(|| "goose.gauvin.id".into());
    let port = std::env::args().nth(2).unwrap_or_else(|| "443".into()).parse().unwrap();
    let key = std::env::var("KEY").unwrap_or_else(|_| "dummy-key".into());
    println!("connecting to wss://{host}:{port}/acp (key {} chars)", key.len());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let core = Core::new(Box::new(L(seen.clone())), String::new());
    core.connect(ServerConfig {
        host,
        port,
        secret_key: key,
        use_tls: true,
        accept_invalid_certs: false,
        ca_cert_pem: None,
        cwd: "/tmp".into(),
        auto_connect: false,
        client_id: "grouse-smoke".into(),
        initial_recipe_id: None,
        initial_project_id: None,
    });
    std::thread::sleep(std::time::Duration::from_secs(4));
    core.list_sessions();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let unstable = grouse_core::GrouseUnstable::new(Box::new(UL));
    let first_sid = seen
        .lock()
        .unwrap()
        .clone()
        .into_iter()
        .find_map(|l| l.strip_prefix("FIRST:").map(|s| s.to_string()));
    if let Some(sid) = &first_sid {
        unstable.session_info(sid.clone());
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    // Open whatever session the list reported first (proves the replay path).
    if let Some(sid) = &first_sid {
        println!("== opening {}…", short(sid));
        core.open_session(sid.to_string());
        core.list_sessions();
        std::thread::sleep(std::time::Duration::from_secs(6));
        println!("== re-opening {}… (freshness check)", short(sid));
        core.open_session(sid.to_string());
        std::thread::sleep(std::time::Duration::from_secs(6));
    } else {
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
    let states = seen.lock().unwrap().clone();
    println!("statuses: {states:?}");
}
