// SPDX-License-Identifier: AGPL-3.0-or-later

//! CacheStore: per-session transcript + tool caches under the UI-supplied
//! cache directory. Pure dumb I/O — NO network, NO uniffi exports; freshness
//! (comparing `updatedAt` against the server's stamp) is the CALLER's job.
//!
//! Mirrors the desktop's cache format (`manager.cpp` cacheFilePath /
//! saveCache / loadCache / saveToolCache / loadToolCache) so an existing
//! desktop cache can be read:
//! - transcript: `<dir>/<session>.json` (session id with `/` escaped to `_`),
//!   a JSON object `{ "updatedAt": <str>, "messages": [ ... ] }` where each
//!   message row carries the desktop's field names (`role`, `text`, `html`,
//!   `title`, `detail`, `output`, `status`, `thought`, `toolCallId`, and
//!   `calls` for toolgroups); we also write `id` (our bubble key) as an extra
//!   key the desktop ignores.
//! - tools: `<dir>/<session>-tools.json`, `{ "tools": [...],
//!   "sessionExtensions": [...], "extensions": [...], "catalog": {...} }`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Item, SessionSummary};

/// Transcript-cache format version.
///
/// Bumped to 2 when the transcript store stopped allowing a replay to append
/// onto a painted cache: caches written before that could hold painted rows
/// FOLLOWED by replayed ones — not the server's order — which could show an old
/// message as the newest on screen, and `save_transcript` stamps the file with
/// the client's own last-known `updatedAt`, so such a cache compared equal to
/// the server's stamp and looked "fresh" forever, suppressing the very replay
/// that would correct it. A v1 file is therefore not merely stale but
/// MIS-ORDERED, so it must not be trusted even when its stamp matches: reading
/// it returns `None` and the next open takes the replay path, which rewrites it
/// in the server's order. This is what self-heals caches already on disk.
/// Bumped to 3 when the cache became the RICH item list
/// (`docs/TRANSCRIPT_MODEL.md`): a v2 file holds the lossy flat `Message`
/// projection, which cannot restore a chart's spec, an MCP app's key, or a
/// toolgroup's children. Reading a v2 file would silently degrade those rows, so
/// it returns `None` and the next open replays and rewrites in the rich shape.
///
/// Bumped to 4 when an INCOMPLETE store (a turn that dropped mid-stream) could
/// still be saved with a non-empty `updatedAt` stamp — `probe_stamp`
/// copied the server's current stamp onto whatever the store held, so the
/// half-finished transcript compared equal to the server forever and the replay
/// that would have completed it was suppressed. The fix writes an empty stamp
/// for an incomplete store (see `save_cache`), but caches already on disk carry
/// the poisoned stamp, so a v3 file is not merely stale but possibly TRUNCATED
/// and must not be trusted: reading it returns `None` and the next open replays
/// and rewrites it.
///
/// Bumped to 8 when a text row started carrying the SERVER's message id
/// alongside the client key (`Item::message_id`). A v7 row has only the key, so
/// a cached prompt cannot be anchored by identity — a reopen falls back to the
/// text-matching adoption that duplicated recent prompts at the bottom of the
/// chat. Reading a v7 file returns `None` so the next open replays and rewrites
/// it with ids.
///
/// v9 (2026-12-09): a v8 cache can hold a message twice. The background fill
/// spliced the server's copy of a row in front of the chat whenever the store
/// held that row under another name (a prompt sent from this client), and a
/// current stamp then kept the duplicate forever. Those files are dropped.
pub const TRANSCRIPT_CACHE_VERSION: u64 = 9;

/// The on-disk transcript file, as its own types: save and load each cost ONE
/// pass, with no intermediate `Value` tree to walk or copy.
#[derive(serde::Serialize, serde::Deserialize)]
struct CachedTranscript {
    v: u64,
    #[serde(rename = "updatedAt", default)]
    updated_at: String,
    #[serde(default)]
    complete: bool,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    items: Vec<Item>,
}

/// The write side, borrowing: serializing `&[Item]` directly is what keeps the
/// save from copying every string a second time.
#[derive(serde::Serialize)]
struct CachedTranscriptRef<'a> {
    v: u64,
    #[serde(rename = "updatedAt")]
    updated_at: &'a str,
    complete: bool,
    endpoint: Option<&'a str>,
    items: &'a [Item],
}

/// The tool catalog cache, mirroring the desktop's tool-cache JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCache {
    pub tools: Vec<String>,
    pub session_extensions: Vec<String>,
    pub extensions: Vec<ExtensionDef>,
    /// Extension name → tool names it contributes.
    pub catalog: BTreeMap<String, Vec<String>>,
}

/// A session's project association and the instruction version last applied to it.
///
/// This is the interim index for chats whose association cannot be read back from
/// Goose's session rows. New chats can instead be enumerated with the `grouse.project`
/// tag filter; existing chats use this persistent local index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAssignment {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_version: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ProjectIndex {
    assignments: BTreeMap<String, ProjectAssignment>,
}

/// One extension definition in the tool cache (the desktop's `ExtDef`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionDef {
    pub name: String,
    #[serde(rename = "type")]
    pub extension_type: String,
    pub attrib: bool,
    pub available_tools: Vec<String>,
    /// The extension's raw JSON blob, passed through untouched.
    pub raw: Value,
}

/// Dumb per-session cache I/O under a fixed directory.
pub struct CacheStore {
    cache_dir: PathBuf,
    endpoint: parking_lot::RwLock<Option<String>>,
    /// Legacy unscoped files are compatible only before the first main-wire
    /// identity is known. A real A -> B transition revokes them.
    legacy_allowed: std::sync::atomic::AtomicBool,
    /// Test/migration inspection readers may inspect an endpoint-scoped file
    /// before negotiation. Production readers keep this false.
    allow_scoped_without_endpoint: std::sync::atomic::AtomicBool,
}

impl CacheStore {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            endpoint: parking_lot::RwLock::new(None),
            legacy_allowed: std::sync::atomic::AtomicBool::new(true),
            allow_scoped_without_endpoint: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Construct an inspection reader for tests and migration tools that must
    /// inspect endpoint-scoped files before negotiation. The core never uses
    /// this constructor for endpoint-authoritative paint decisions.
    pub fn new_for_inspection(cache_dir: PathBuf) -> Self {
        let store = Self::new(cache_dir);
        store
            .allow_scoped_without_endpoint
            .store(true, std::sync::atomic::Ordering::SeqCst);
        store
    }

    /// Bind subsequent cache reads/writes to one server endpoint. Returns true
    /// when the identity changed, so the core can discard endpoint-local paint.
    pub fn set_endpoint(&self, endpoint: &str) -> bool {
        if endpoint.is_empty() {
            return false;
        }
        let mut current = self.endpoint.write();
        if current.as_deref() == Some(endpoint) {
            return false;
        }
        if current.is_some() {
            self.legacy_allowed
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        *current = Some(endpoint.to_string());
        true
    }

    pub fn endpoint(&self) -> Option<String> {
        self.endpoint.read().clone()
    }

    /// Make an independent cache view for one owning endpoint. The directory is
    /// shared (including Roam identity and pin files), but transcript, directory,
    /// and tool-cache identity is not: a main-wire URL must never tag a peer's
    /// cache, and two peers must not share one mutable endpoint tag.
    pub fn scoped(&self, endpoint: &str) -> Self {
        let scoped = Self::new(self.cache_dir.clone());
        scoped.set_endpoint(endpoint);
        scoped
    }

    fn endpoint_matches(&self, cached: Option<&str>) -> bool {
        match (self.endpoint(), cached) {
            // Before negotiation, only an unscoped legacy file is eligible.
            // A file explicitly written for another server must not preload.
            (None, None) => true,
            (None, Some(_)) => self
                .allow_scoped_without_endpoint
                .load(std::sync::atomic::Ordering::SeqCst),
            // Legacy unscoped paint is readable only during the initial main-wire
            // negotiation; it is revalidated by the next authoritative replay.
            // An A -> B transition revokes it, and a peer cache must never inherit
            // an unscoped/main-wire file: session ids and cwds belong to another
            // server.
            (Some(current), None) => {
                !current.starts_with("roam:")
                    && self
                        .legacy_allowed
                        .load(std::sync::atomic::Ordering::SeqCst)
            },
            (Some(current), Some(cached)) => current == cached,
        }
    }

    /// The cache root the core was constructed with (roam identity etc.).
    pub fn dir(&self) -> &Path {
        &self.cache_dir
    }

    /// `<dir>/<session>.json`, `/` escaped to `_` (desktop `cacheFilePath`).
    fn transcript_path(&self, session_id: &str) -> PathBuf {
        self.cache_dir.join(format!("{}.json", escape(session_id)))
    }

    /// `<dir>/<session>-tools.json` (desktop `toolCacheFilePath`).
    fn tools_path(&self, session_id: &str) -> PathBuf {
        self.cache_dir.join(format!("{}-tools.json", escape(session_id)))
    }

    /// `<dir>/my-day.json`: the last My Day envelope the server answered with.
    ///
    /// Not keyed by session: it is the assistant's board, one per server, and it
    /// is what lets the tab paint its rows on open instead of waiting for four
    /// tool calls over a hidden session (which, on roam, is seconds of blank).
    /// Only a COMPLETE answer is ever written here (see `save_tasks`), so a
    /// partial refresh cannot become the thing the next open shows.
    fn tasks_path(&self) -> PathBuf {
        self.cache_dir.join("my-day.json")
    }

    /// The cached My Day envelope, if there is one.
    pub fn load_tasks(&self) -> Option<String> {
        let text = fs::read_to_string(self.tasks_path()).ok()?;
        // Only an object we could have written: a truncated file (a killed
        // process) must read as "no cache", never as a payload the tab parses.
        let parsed: Value = serde_json::from_str(&text).ok()?;
        parsed.as_object()?;
        // New files carry their endpoint and payload in one atomic write. The
        // old raw-envelope shape remains a legacy main-wire cache; a peer view
        // rejects it rather than borrowing another server's board.
        let (endpoint, payload) = if let Some(envelope) = parsed.get("envelope") {
            (
                parsed
                    .get("_grouseCacheEndpoint")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                envelope.clone(),
            )
        } else {
            (None, parsed)
        };
        if !self.endpoint_matches(endpoint.as_deref()) {
            return None;
        }
        payload.as_object()?;
        Some(payload.to_string())
    }

    /// Persist a My Day envelope. `complete` is the caller's judgement that every
    /// section came back from the server — a partial one would be replayed as if
    /// it were the board.
    pub fn save_tasks(&self, json: &str, complete: bool) {
        if !complete {
            return;
        }
        let Ok(envelope) = serde_json::from_str::<Value>(json) else {
            return;
        };
        if !envelope.is_object() {
            return;
        }
        let wrapped = serde_json::json!({
            "_grouseCacheEndpoint": self.endpoint(),
            "envelope": envelope,
        });
        let _ = write_json(&self.tasks_path(), &wrapped);
    }

    /// Persist a session transcript as the RICH item list. An empty transcript
    /// (or empty session id) is not cached, so `load_transcript` reports
    /// `None` for it: a file left behind from an earlier, non-empty save would
    /// otherwise keep painting rows the server no longer has. Returns whether
    /// the file was written.
    pub fn save_transcript(
        &self,
        session_id: &str,
        items: &[Item],
        updated_at: &str,
        complete: bool,
    ) -> bool {
        if session_id.is_empty() {
            return true;
        }
        if items.is_empty() {
            let _ = fs::remove_file(self.transcript_path(session_id));
            return true;
        }
        // Borrowed view, serialized straight: `to_value(items)` built a whole
        // `Value` tree and then threw it away, which is a second copy of every
        // string in the conversation.
        //
        // Does this file reach the session's ORIGIN? A tail-first open caches
        // the recent rows and fetches the rest in the background
        // (docs/TRANSCRIPT_MODEL.md, "Windows"), so "settled" and "stale" are
        // no longer enough to describe it: a fresh, settled, PARTIAL cache must
        // still page the server for its history, and a complete one must not.
        // Absent (every cache written before this) reads as false, which costs
        // one page once and then self-heals.
        let endpoint = self.endpoint();
        let file = CachedTranscriptRef {
            v: TRANSCRIPT_CACHE_VERSION,
            updated_at,
            complete,
            endpoint: endpoint.as_deref(),
            items,
        };
        let Ok(bytes) = serde_json::to_vec(&file) else {
            return false;
        };
        atomic_write(&self.transcript_path(session_id), &bytes).is_ok()
    }

    /// Load a session transcript as the rich item list. Returns `(items,
    /// updatedAt)`; the caller compares `updatedAt` against the session list for
    /// freshness. `None` when the file is missing, corrupt, or holds no items
    /// (desktop `loadCache` semantics).
    /// Returns `(items, updatedAt, complete)`; `complete` is whether the file
    /// reaches the session's origin (see [`Self::save_transcript`]).
    pub fn load_transcript(&self, session_id: &str) -> Option<(Vec<Item>, String, bool)> {
        let bytes = fs::read(self.transcript_path(session_id)).ok()?;
        // ONE parse, straight into the types. The old shape parsed to `Value` and
        // then deep-cloned every item out of the tree to deserialize it, so a
        // conversation was copied twice before a single row was painted — and this
        // runs on the UI thread on EVERY chat switch (plan_cache_paint).
        if let Ok(file) = serde_json::from_slice::<CachedTranscript>(&bytes) {
            if file.v == TRANSCRIPT_CACHE_VERSION {
                if !self.endpoint_matches(file.endpoint.as_deref()) {
                    return None;
                }
                if file.items.is_empty() {
                    return None;
                }
                return Some((file.items, file.updated_at, file.complete));
            }
            // Right shape, wrong version: a pre-rich cache is lossy and its own
            // stamp can make it look fresh, so treat it as absent (the caller then
            // replays and rewrites it). One-time; the format is stamped from here on.
            return None;
        }
        // Something in the file did not match the types. Fall back to the lenient
        // read, which SKIPS an item it cannot parse instead of throwing away the
        // whole conversation — a half-broken cache is still a better paint than an
        // empty chat, and the replay repairs it.
        self.load_transcript_lenient(&bytes)
    }

    /// The pre-2026-11-20 read: `Value` tree, per-item parse, bad rows skipped.
    /// Kept as the fallback for a file the typed parse rejects.
    fn load_transcript_lenient(&self, bytes: &[u8]) -> Option<(Vec<Item>, String, bool)> {
        let root: Value = serde_json::from_slice(bytes).ok()?;
        if root.get("v").and_then(Value::as_u64) != Some(TRANSCRIPT_CACHE_VERSION) {
            return None;
        }
        if !self.endpoint_matches(root.get("endpoint").and_then(Value::as_str)) {
            return None;
        }
        let updated_at = root
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let complete = root
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let arr = root.get("items")?.as_array()?;
        if arr.is_empty() {
            return None;
        }
        let mut skipped = false;
        let items: Vec<Item> = arr
            .iter()
            .filter_map(|v| match serde_json::from_value(v.clone()) {
                Ok(item) => Some(item),
                Err(_) => {
                    skipped = true;
                    None
                }
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        // The surviving rows are a PARTIAL conversation. A fresh stamp here
        // would suppress the replay that would fetch the missing ones, so the
        // store must look unsettled: `plan_paint` treats an empty stamp as a
        // reason to load, and `complete: false` keeps paging honest.
        if skipped {
            Some((items, String::new(), false))
        } else {
            Some((items, updated_at, complete))
        }
    }

    /// Delete a session's cached transcript and its tool cache.
    ///
    /// Reload must INVALIDATE, not merely disbelieve: `plan_paint` can ignore a
    /// cache's freshness, but a file that is wrong (a truncated turn, rows this
    /// client cannot reconcile) is still there to be merged into or re-saved
    /// from. Removing it makes the next open a genuine rebuild from the server.
    /// Best-effort — a missing file is the success case.
    pub fn forget(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let _ = fs::remove_file(self.transcript_path(session_id));
        let _ = fs::remove_file(self.tools_path(session_id));
    }

    /// Persist the session directory (the drawer's names + the per-session
    /// cwd side-table) so the UI can render it before the first session/list
    /// round trip. Returns whether the file was written.
    pub fn save_directory(
        &self,
        sessions: &[SessionSummary],
        cwds: &BTreeMap<String, String>,
    ) -> bool {
        if sessions.is_empty() {
            return true;
        }
        let arr = sessions
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "title": s.title,
                    "updatedAt": s.updated_at,
                    "projectId": s.project_id,
                    "messageCount": s.message_count,
                    "model": s.model,
                    "hasRecipe": s.has_recipe,
                    "lastMessageSnippet": s.last_message_snippet,
                    "cwd": cwds.get(&s.id),
                })
            })
            .collect::<Vec<_>>();
        write_json(
            &self.directory_path(),
            &serde_json::json!({
                "cached": true,
                "endpoint": self.endpoint(),
                "sessions": arr,
            }),
        )
    }

    /// Load the cached session directory (names + cwds). `None` when missing
    /// or corrupt.
    pub fn load_directory(&self) -> Option<(Vec<SessionSummary>, BTreeMap<String, String>)> {
        let bytes = fs::read(self.directory_path()).ok()?;
        let root: Value = serde_json::from_slice(&bytes).ok()?;
        if !self.endpoint_matches(root.get("endpoint").and_then(Value::as_str)) {
            return None;
        }
        let arr = root.get("sessions")?.as_array()?;
        if arr.is_empty() {
            return None;
        }
        let mut cwds = BTreeMap::new();
        let sessions = arr
            .iter()
            .filter_map(|el| {
                let id = el.get("id")?.as_str()?.to_string();
                if let Some(cwd) = el.get("cwd").and_then(Value::as_str) {
                    cwds.insert(id.clone(), cwd.to_string());
                }
                Some(SessionSummary {
                    mode: None,
                    id,
                    title: el
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    updated_at: el
                        .get("updatedAt")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    last_message_snippet: el
                        .get("lastMessageSnippet")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string()),
                    project_id: el
                        .get("projectId")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string()),
                    message_count: el.get("messageCount").and_then(Value::as_i64).unwrap_or(0),
                    model: el
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    has_recipe: el
                        .get("hasRecipe")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    // The cache is a replay of the last list; a cached summary is
                    // never "new" — has_new is live-only, derived from the hub.
                    has_new: false,
                    archived: false,
                    cached: true,
                })
            })
            .collect::<Vec<_>>();
        if sessions.is_empty() {
            return None;
        }
        Some((sessions, cwds))
    }

    fn directory_path(&self) -> PathBuf {
        self.cache_dir.join("directory.json")
    }

    fn project_index_path(&self) -> PathBuf {
        self.cache_dir.join("project-index.json")
    }

    fn load_project_index(&self) -> ProjectIndex {
        fs::read(self.project_index_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_project_index(&self, index: &ProjectIndex) -> bool {
        let Ok(bytes) = serde_json::to_vec(index) else {
            return false;
        };
        atomic_write(&self.project_index_path(), &bytes).is_ok()
    }

    /// The locally persisted association for a session, if one exists.
    pub fn project_assignment(&self, session_id: &str) -> Option<ProjectAssignment> {
        if session_id.is_empty() {
            return None;
        }
        self.load_project_index().assignments.remove(session_id)
    }

    /// Insert or replace a session's project association and applied instruction version.
    pub fn put_project_assignment(
        &self,
        session_id: &str,
        assignment: ProjectAssignment,
    ) -> bool {
        if session_id.is_empty() || assignment.project_id.is_empty() {
            return false;
        }
        let mut index = self.load_project_index();
        index.assignments.insert(session_id.to_string(), assignment);
        self.save_project_index(&index)
    }

    /// Remove a session's local association. Missing rows are already removed.
    pub fn remove_project_assignment(&self, session_id: &str) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let mut index = self.load_project_index();
        if index.assignments.remove(session_id).is_none() {
            return true;
        }
        self.save_project_index(&index)
    }

    /// Session IDs currently associated with a project, in stable order.
    pub fn project_sessions(&self, project_id: &str) -> Vec<String> {
        if project_id.is_empty() {
            return Vec::new();
        }
        self.load_project_index()
            .assignments
            .into_iter()
            .filter(|(_, assignment)| assignment.project_id == project_id)
            .map(|(session_id, _)| session_id)
            .collect()
    }

    /// Persist the tool catalog for a session. Returns whether the file was
    /// written.
    pub fn save_tools(&self, session_id: &str, tools: &ToolCache) -> bool {
        self.save_tools_with_freshness(session_id, tools, "")
    }

    /// Persist a tool catalog as paint-only data with its endpoint and
    /// freshness token. The token is supplied by the caller, never inferred
    /// from the catalog contents.
    pub fn save_tools_with_freshness(
        &self,
        session_id: &str,
        tools: &ToolCache,
        freshness: &str,
    ) -> bool {
        if session_id.is_empty() {
            return true;
        }
        let Ok(mut root) = serde_json::to_value(tools) else {
            return false;
        };
        let Some(object) = root.as_object_mut() else {
            return false;
        };
        object.insert("cached".into(), Value::Bool(true));
        object.insert(
            "endpoint".into(),
            self.endpoint().map_or(Value::Null, Value::String),
        );
        object.insert("freshness".into(), Value::String(freshness.to_string()));
        write_json(&self.tools_path(session_id), &root)
    }

    /// Load the tool catalog and its cache metadata. `None` when missing,
    /// corrupt, or written for a different endpoint.
    pub fn load_tools_with_state(&self, session_id: &str) -> Option<(ToolCache, String, bool)> {
        let bytes = fs::read(self.tools_path(session_id)).ok()?;
        let root: Value = serde_json::from_slice(&bytes).ok()?;
        if !self.endpoint_matches(root.get("endpoint").and_then(Value::as_str)) {
            return None;
        }
        let cached = root.get("cached").and_then(Value::as_bool).unwrap_or(true);
        let freshness = root
            .get("freshness")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let tools = serde_json::from_value(root).ok()?;
        Some((tools, freshness, cached))
    }

    /// Load the tool catalog for a session. `None` when missing or corrupt.
    pub fn load_tools(&self, session_id: &str) -> Option<ToolCache> {
        self.load_tools_with_state(session_id)
            .map(|(tools, _, _)| tools)
    }
}

fn escape(session_id: &str) -> String {
    session_id.replace('/', "_")
}

fn write_json(path: &Path, value: &Value) -> bool {
    let Ok(bytes) = serde_json::to_vec(value) else {
        return false;
    };
    atomic_write(path, &bytes).is_ok()
}

/// Write `data` to `path` atomically (S-RC-5): a temp file in the same
/// directory, fsync'd, then renamed over the target — mirroring the desktop's
/// mktemp+swap discipline in `scripts/build-android-libs.sh`. A crash or
/// partial write never leaves a truncated/zero-length cache file, and the
/// rename is atomic on POSIX.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.tmp{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("cache"),
        std::process::id()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    // Durable rename: fsync the directory so the swap survives a crash.
    if let Some(parent) = path.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

/// Force 0600 perms on a file (POSIX), for the roam identity secret (S-RC-5).
#[cfg(unix)]
pub(crate) fn make_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(test)]
mod tests {
    use crate::SessionSummary;
    use std::collections::BTreeMap;
    use std::fs;

    use crate::{Item, ItemKind, ToolCall};

    use super::{CacheStore, ExtensionDef, ProjectAssignment, ToolCache};

    fn temp_cache_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("grouse-cache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp cache dir");
        dir
    }

    fn text(id: &str, kind: ItemKind, t: &str) -> Item {
        Item {
            created: 0,
            id: id.into(),
            kind,
            text: t.into(),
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

    #[test]
    fn endpoint_scoped_cache_rejects_foreign_identity_and_accepts_legacy() {
        let dir = temp_cache_dir("endpoint");
        let store = CacheStore::new(dir.clone());
        assert!(store.set_endpoint("ws://one"));
        let items = vec![text("m1", ItemKind::Agent, "one")];
        assert!(store.save_transcript("s", &items, "messages:1", true));
        assert!(store.load_transcript("s").is_some());
        assert!(store.set_endpoint("ws://two"));
        assert!(
            store.load_transcript("s").is_none(),
            "foreign endpoint cache was painted"
        );

        let legacy = CacheStore::new(dir);
        assert!(legacy.save_transcript("legacy", &items, "messages:1", true));
        assert!(legacy.set_endpoint("ws://two"));
        let (_, stamp, complete) = legacy
            .load_transcript("legacy")
            .expect("legacy paint remains");
        assert_eq!(stamp, "messages:1");
        assert!(complete);

        let peer = legacy.scoped("roam:peer:fingerprint");
        assert!(
            peer.load_transcript("legacy").is_none(),
            "a peer must not inherit an unscoped/main-wire cache"
        );
        let other = legacy.scoped("ws://other");
        assert!(other.load_transcript("s").is_none());

        let tools = ToolCache::default();
        assert!(legacy.save_tools_with_freshness("tools", &tools, "stamp-1"));
        let (_, freshness, cached) = legacy.load_tools_with_state("tools").unwrap();
        assert_eq!(freshness, "stamp-1");
        assert!(cached);

        // The first negotiation accepted the legacy file, but a real endpoint
        // transition must revoke that compatibility for colliding session ids.
        assert!(legacy.set_endpoint("ws://three"));
        assert!(legacy.load_transcript("legacy").is_none());
        let _ = fs::remove_dir_all(legacy.dir());
    }

    #[test]
    fn forget_removes_the_transcript_and_the_tool_cache() {
        // A reload invalidates: the file must be GONE, not merely disbelieved —
        // a wrong cache left on disk is one a later open can merge into or
        // re-save from, which is the thing the reload exists to escape.
        let dir = temp_cache_dir("forget");
        let store = CacheStore::new(dir.clone());
        let items = vec![text("m1", ItemKind::Agent, "hi")];
        assert!(store.save_transcript("s", &items, "2026-10-31T00:00:00Z", true));
        assert!(store.load_transcript("s").is_some());

        store.forget("s");
        assert!(store.load_transcript("s").is_none(), "transcript must be gone");

        // Idempotent, and a blank id is not a directory-wide wipe.
        store.forget("s");
        store.forget("");
        assert!(dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_transcript_round_trip() {
        let dir = temp_cache_dir("roundtrip");
        let store = CacheStore::new(dir.clone());
        let mut items = vec![
            text("m1", ItemKind::User, "hi"),
            text("m2", ItemKind::Agent, "hello there"),
            Item {
                created: 0,
                id: "t1".into(),
                kind: ItemKind::Tool,
                text: "Bash".into(),
                detail: "ls".into(),
                output: "out".into(),
                status: "completed".into(),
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
            },
            text("@1", ItemKind::Thought, "hmm"),
        ];
        // The server clock is part of the rich row: a cache that dropped it
        // sorted every painted row to the end of a merged timeline.
        items[0].created = 1_710_000_000;

        assert!(store.save_transcript("sess/1", &items, "2026-08-12T10:00:00Z", true));
        let (loaded, updated_at, complete) =
            store.load_transcript("sess/1").expect("cache must load back");
        assert!(complete, "a saved complete transcript says so");
        assert_eq!(updated_at, "2026-08-12T10:00:00Z");
        assert_eq!(loaded[0].created, 1_710_000_000, "the timeline clock is cached");
        assert_eq!(loaded, items, "the rich snapshot must round-trip exactly");

        // Desktop file naming: `/` escaped to `_`, `.json` suffix.
        assert!(dir.join("sess_1.json").exists());

        // Empty transcripts are not cached (desktop semantics) → None on load.
        assert!(store.save_transcript("empty", &[], "2026-08-12T10:00:00Z", true));
        assert!(store.load_transcript("empty").is_none());

        // Saving an EMPTY transcript must remove an earlier file, not just skip
        // the write: a stale file left on disk keeps painting deleted rows.
        assert!(dir.join("sess_1.json").exists());
        assert!(store.save_transcript("sess/1", &[], "2026-08-12T11:00:00Z", true));
        assert!(!dir.join("sess_1.json").exists(), "the stale file must be gone");
        assert!(store.load_transcript("sess/1").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rich_cache_round_trips_charts_apps_and_toolgroups() {
        // The whole point of the rich cache: a chart keeps its spec, an MCP app
        // keeps its key, and a collapsed toolgroup keeps its children — none of
        // which the old flat `Message` projection could carry.
        let dir = temp_cache_dir("rich");
        let store = CacheStore::new(dir.clone());
        let items = vec![
            Item {
                created: 0,
                id: "c1".into(),
                kind: ItemKind::Chart,
                text: "Sankey".into(),
                detail: r#"{"nodes":[]}"#.into(),
                output: String::new(),
                status: "completed".into(),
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
            },
            Item {
                created: 0,
                id: "a1".into(),
                kind: ItemKind::McpApp,
                text: "Dashboard".into(),
                detail: r#"{"range":"7d"}"#.into(),
                output: String::new(),
                status: "completed".into(),
                app_key: "assistantmonitor|ui://x/dashboard".into(),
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
            },
            Item {
                created: 0,
                id: "t1".into(),
                kind: ItemKind::ToolGroup,
                text: String::new(),
                detail: String::new(),
                output: String::new(),
                status: String::new(),
                app_key: String::new(),
                calls: vec![
                    ToolCall {
                        id: "t1".into(),
                        title: "Bash".into(),
                        detail: "ls".into(),
                        output: "a".into(),
                        status: "completed".into(),
                        thought: String::new(),
                        seq: 0,
                        steps: Vec::new(),
                    },
                    ToolCall {
                        id: "t2".into(),
                        title: "Read".into(),
                        detail: "f".into(),
                        output: "b".into(),
                        status: "completed".into(),
                        thought: String::new(),
                        seq: 1,
                        steps: Vec::new(),
                    },
                ],
                // The run's framing must survive the cache like everything else:
                // a reloaded chat keeps its step labels.
                thought: "Let me run the pair.".into(),
                summary: "Let me run the pair".into(),
                steps: Vec::new(),
                seq: 0,
                attachments: 0,
                files: Vec::new(),
                images: Vec::new(),
                message_id: String::new(),
                card: String::new(),
            },
        ];
        assert!(store.save_transcript("s1", &items, "2026-08-12T10:00:00Z", true));
        let (loaded, _, _) = store.load_transcript("s1").unwrap();
        assert_eq!(loaded, items);
        assert_eq!(loaded[1].app_key, "assistantmonitor|ui://x/dashboard");
        assert_eq!(loaded[2].calls.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pre_rich_transcript_caches_are_never_trusted() {
        // A v2 file holds the lossy flat projection (its own stamp can make it
        // look fresh) and cannot restore charts/apps, so it must read as absent
        // and force the replay that rewrites it in the rich shape.
        let dir = temp_cache_dir("version");
        let store = CacheStore::new(dir.clone());
        fs::write(
            dir.join("s1.json"),
            r#"{"v":2,"updatedAt":"2026-08-12T10:00:00Z","messages":[{"id":"m1","role":"agent","text":"old","html":""}]}"#,
        )
        .unwrap();
        assert!(
            store.load_transcript("s1").is_none(),
            "a pre-rich cache must force a replay, not be trusted"
        );

        // The current format is trusted, and carries the stamp through.
        let items = vec![text("m1", ItemKind::Agent, "new")];
        assert!(store.save_transcript("s1", &items, "2026-08-12T10:00:00Z", true));
        let (loaded, updated_at, _) = store.load_transcript("s1").expect("v3 cache loads");
        assert_eq!(updated_at, "2026-08-12T10:00:00Z");
        assert_eq!(loaded, items);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lenient_load_with_a_skipped_row_is_unsettled() {
        // A malformed item makes the typed parse fail; the lenient fallback
        // keeps the readable rows but must NOT keep the fresh stamp, or the
        // replay that would repair the missing row is suppressed forever.
        let dir = temp_cache_dir("lenient");
        let store = CacheStore::new(dir.clone());
        let raw = serde_json::json!({
            "v": super::TRANSCRIPT_CACHE_VERSION,
            "updatedAt": "2026-11-22T21:00:00Z",
            "complete": true,
            "items": [
                {
                    "id": "m1", "kind": "Agent", "text": "kept", "detail": "",
                    "output": "", "status": "", "app_key": "", "calls": []
                },
                { "id": "broken" }
            ]
        });
        fs::write(dir.join("s1.json"), raw.to_string()).unwrap();
        let (items, updated_at, complete) = store
            .load_transcript("s1")
            .expect("the readable row is still a useful paint");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "m1");
        assert_eq!(updated_at, "", "a partial read is never fresh");
        assert!(!complete, "a partial read does not reach the origin");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_freshness_is_the_callers_job() {
        let dir = temp_cache_dir("fresh");
        let store = CacheStore::new(dir.clone());
        let items = vec![text("m1", ItemKind::User, "hi")];

        store.save_transcript("s1", &items, "2026-08-12T09:00:00Z", true);
        let (_, updated_at, _) = store.load_transcript("s1").unwrap();

        // The store is dumb I/O: the caller compares the cached stamp against
        // the server's. A newer server stamp ⇒ stale cache.
        let server_updated_at = "2026-08-12T10:00:00Z";
        let is_fresh = |cached: &str, server: &str| {
            !cached.is_empty() && cached == server
        };
        assert!(!is_fresh(&updated_at, server_updated_at));

        // Re-saving with the server stamp makes the cache fresh again.
        store.save_transcript("s1", &items, server_updated_at, true);
        let (_, updated_at, _) = store.load_transcript("s1").unwrap();
        assert!(is_fresh(&updated_at, server_updated_at));

        // Missing and corrupt files both read as None (no panics).
        assert!(store.load_transcript("nope").is_none());
        fs::write(dir.join("corrupt.json"), b"not json").unwrap();
        assert!(store.load_transcript("corrupt").is_none());
        fs::write(dir.join("emptyarr.json"), r#"{"v":3,"updatedAt":"x","items":[]}"#).unwrap();
        assert!(store.load_transcript("emptyarr").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_round_trip() {
        let dir = temp_cache_dir("directory");
        let store = CacheStore::new(dir.clone());
        let sessions = vec![SessionSummary {
            mode: None,
            id: "sess/1".into(),
            title: "Chat one".into(),
            updated_at: "2026-08-12T10:00:00Z".into(),
            last_message_snippet: Some("hi".into()),
            project_id: Some("proj-a".into()),
            message_count: 42,
            model: "gpt-4o".into(),
            has_recipe: true,
            has_new: false,
            archived: false,
            cached: false,
        }];
        let mut cwds = BTreeMap::new();
        cwds.insert("sess/1".into(), "/tmp".into());
        assert!(store.save_directory(&sessions, &cwds));
        let (loaded, cwds2) = store.load_directory().expect("directory must load back");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "sess/1");
        assert_eq!(loaded[0].title, "Chat one");
        assert_eq!(loaded[0].project_id.as_deref(), Some("proj-a"));
        assert_eq!(loaded[0].message_count, 42);
        assert_eq!(cwds2.get("sess/1").map(String::as_str), Some("/tmp"));
        // Empty saves no-op (existing file untouched); a store with no
        // prior file loads None.
        assert!(store.save_directory(&[], &BTreeMap::new()));
        let empty_store = CacheStore::new(dir.join("other"));
        assert!(empty_store.load_directory().is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn project_index_persists_associations_and_versions() {
        let dir = temp_cache_dir("project-index");
        let store = CacheStore::new(dir.clone());
        let assignment = ProjectAssignment {
            project_id: "alpha".into(),
            instruction_version: Some("2026-12-27T22:00:00Z".into()),
        };
        assert!(store.put_project_assignment("s1", assignment.clone()));
        assert!(store.put_project_assignment(
            "s2",
            ProjectAssignment {
                project_id: "beta".into(),
                instruction_version: None,
            },
        ));
        assert_eq!(store.project_assignment("s1"), Some(assignment));
        assert_eq!(store.project_sessions("alpha"), vec!["s1".to_string()]);
        assert_eq!(store.project_sessions("beta"), vec!["s2".to_string()]);

        // A new store instance reads the same on-disk index.
        let reloaded = CacheStore::new(dir.clone());
        assert_eq!(
            reloaded.project_assignment("s1").unwrap().instruction_version,
            Some("2026-12-27T22:00:00Z".into())
        );
        assert!(reloaded.remove_project_assignment("s1"));
        assert!(reloaded.project_assignment("s1").is_none());
        assert!(reloaded.project_sessions("alpha").is_empty());
        assert!(!reloaded.put_project_assignment("", ProjectAssignment::default()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_tools_round_trip() {
        let dir = temp_cache_dir("tools");
        let store = CacheStore::new(dir.clone());
        let cache = ToolCache {
            tools: vec!["bash".into(), "read".into()],
            session_extensions: vec!["core".into()],
            extensions: vec![ExtensionDef {
                name: "core".into(),
                extension_type: "builtin".into(),
                attrib: true,
                available_tools: vec!["bash".into()],
                raw: serde_json::json!({"version": 1}),
            }],
            catalog: BTreeMap::from([("core".into(), vec!["bash".into(), "read".into()])]),
        };

        assert!(store.save_tools("s1", &cache));
        assert_eq!(store.load_tools("s1").unwrap(), cache);

        // Desktop-compatible field names on disk.
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("s1-tools.json")).unwrap()).unwrap();
        assert_eq!(raw["sessionExtensions"][0], "core");
        assert_eq!(raw["extensions"][0]["name"], "core");
        assert_eq!(raw["extensions"][0]["type"], "builtin");
        assert_eq!(raw["extensions"][0]["attrib"], true);
        assert_eq!(raw["extensions"][0]["availableTools"][0], "bash");
        assert_eq!(raw["extensions"][0]["raw"]["version"], 1);
        assert_eq!(raw["catalog"]["core"][1], "read");

        // Missing → None.
        assert!(store.load_tools("nope").is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
