// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#include <QString>

#include <atomic>
#include <cstdint>

class QObject;

/**
 * CoreBridge — the ONLY path from QML to the wire (the thin client).
 *
 * dlopens `libgrouse_core.so` (the grouse-core cdylib built by
 * `cargo build --release -p grouse-core`) and resolves every `grouse_*`
 * symbol the C ABI exports. The core owns the ACP connection, the transcript,
 * streaming, reconnect and the roam transport. This class is deliberately NOT
 * a QObject: it is a process-scoped singleton that
 *
 *   (a) resolves the exact `extern "C"` symbols (matching core/grouse-core/
 *       src/capi.rs) and exposes them as a typed `AimsApi` table, and
 *   (b) installs the static `GrouseCoreListener` callback table, whose
 *       entries run on the core's worker thread and marshal every event onto
 *       the Qt main thread (queued QMetaObject::invokeMethod on the Manager),
 *       then dispatch to the Manager's bridge handlers — so NO QObject or UI
 *       state is ever touched off-main.
 *
 * Search order for the shared library (copied verbatim from the deleted
 * RoamTransport): env `GROUSE_CORE` -> <appdir>/../lib -> /app/lib -> system.
 * The core is dlopen'd; the CMake target does NOT link it.
 */
class CoreBridge
{
public:
    /// Every `grouse_*` symbol exported by capi.rs, as a plain C function
    /// table. Strings are malloc'd UTF-8 owned by the core; free with
    /// `grouse_string_free` (`takeString` does this).
    struct AimsApi {
        // Generic intents first: the ABI version gates the rest.
        unsigned int (*grouse_abi_version)(void);
        // lifecycle / stable intents
        void *(*grouse_core_create)(const void *listener, void *user_data,
                                    const char *cache_dir, char **out_err);
        void (*grouse_core_free)(void *h);
        void (*grouse_string_free)(char *s);
        // Notification policy (pure functions, no handle): the same Rust implementation
        // the phone calls, so the envelope and the show/don't-show rule cannot drift.
        char *(*grouse_push_parse)(const char *raw);
        char *(*grouse_push_decide)(const char *envelope_json, const char *context_json);
        /// As grouse_push_decide, with the run id announced for the last
        /// notification: JSON string, JSON null, or a plain C string / nullptr.
        /// The context JSON carries `armed_owner` (bare roam peer label); the
        /// returned decision carries `reply_session`, the ONLY verified Reply
        /// / deep-link target. Both landed in ABI 19 without changing this
        /// signature, so the ABI gate (not this table) keeps an older .so out.
        char *(*grouse_push_decide_run)(const char *envelope_json, const char *context_json,
                                        const char *announced_run_json_or_null);
        void (*grouse_connect)(void *h, const char *config_json, char **out_err);
        /// Bring the wire up without binding (or repainting) any session.
        void (*grouse_connect_attach)(void *h, const char *config_json, char **out_err);
        void (*grouse_disconnect)(void *h);
        void (*grouse_new_session)(void *h, const char *recipe_id, const char *project_id, char **out_err);
        /// The same, plus a mode tag written at creation (`grouse.mode`: dev).
        void (*grouse_new_session_with_mode)(void *h, const char *recipe_id,
                                             const char *project_id, const char *mode,
                                             char **out_err);
        void (*grouse_open_session)(void *h, const char *session_id);
        void (*grouse_refresh_session)(void *h, const char *session_id, int full);
        void (*grouse_list_sessions)(void *h);
        void (*grouse_load_cached_transcript)(void *h, const char *session_id);
        void (*grouse_flush_caches)(void *h);
        void (*grouse_send_prompt)(void *h, const char *prompt_json,
                                   const char *expect_json, char **out_err);
        // Attachments by local path: the core uploads them to the server and
        // the prompt carries a resource_link per file. Needed because goose
        // DROPS a `resource` block whose contents are a base64 blob.
        void (*grouse_send_prompt_with_paths)(void *h, const char *prompt_json,
                                              const char *paths_json,
                                              const char *expect_json,
                                              char **out_err);
        // Fetch a file the SERVER shared (an ItemKind::File row) into this
        // client's cache. Chunked by the core; progress and the local path
        // arrive on `on_file`.
        void (*grouse_fetch_file)(void *h, const char *session_id, const char *path,
                                  const char *name, const char *mime,
                                  const char *sha256, char **out_err);
        void (*grouse_cancel)(void *h);
        void (*grouse_set_config_option)(void *h, const char *config_id,
                                         const char *value, char **out_err);
        void (*grouse_rename_session)(void *h, const char *id, const char *title);
        // Open (or create) a thread's own conversation and name the one on screen —
        // the label -> session map lives on the server, so both clients converge on
        // the same chat (CONTRACT §3.6).
        void (*grouse_open_thread)(void *h, const char *label);
        // One board item's own chat (an ISSUE chat), and the + box that creates an item
        // and opens its chat (ABI 28).
        void (*grouse_open_issue)(void *h, const char *item_id);
        void (*grouse_new_issue)(void *h, const char *text);
        // The Send tap on a drafted reply; `content` is the hash the card showed (ABI 29).
        void (*grouse_prepared_send)(void *h, const char *id, const char *content,
                                     const char *to, const char *cc);
        char *(*grouse_current_thread_label)(void *h);
        void (*grouse_archive_session)(void *h, const char *id);
        void (*grouse_unarchive_session)(void *h, const char *id);
        void (*grouse_delete_session)(void *h, const char *id);
        void (*grouse_respond_permission)(void *h, const char *tool_call_id,
                                          const char *outcome_json);
        // stable getters
        char *(*grouse_status)(void *h);
        int (*grouse_ready)(void *h);
        /// MAIN wire is up, even with no session bound (attach/reconnect).
        int (*grouse_connected)(void *h);
        /// Read-only JSON snapshot of the session endpoint's EndpointCapabilities.
        char *(*grouse_capabilities)(void *h, const char *session_id);
        // model-written run labels (issue #13)
        void (*grouse_set_run_summaries)(void *h, int on);
    // Outbound image rescale (CONTRACT §8.1): core policy, UI toggle.
    void (*grouse_set_features)(void *h, int on);
    int (*grouse_features)(void *h);
    void (*grouse_set_assistant_stack)(void *h, int on);
    int (*grouse_assistant_stack)(void *h);
    void (*grouse_set_image_rescale)(void *h, int on);
    int (*grouse_image_rescale)(void *h);
        // My Day (CONTRACT §3.3): assistant-state's items over a deterministic
        // tools/call. The lists come back on the `on_tasks` callback.
        void (*grouse_tasks_refresh)(void *h);
        // The active chat's work lanes (CONTRACT §3.7): delegate/sub-agent runs and
        // anything still in flight, as a JSON array. Optional like the paint above.
        char *(*grouse_activity)(void *h);
        // Paint the cached board (marked `cached` on on_tasks) before refreshing.
        // Optional deliberately: a core that predates it paints nothing, and the
        // page then behaves exactly as it did before the cache existed.
        int (*grouse_tasks_paint)(void *h);
        void (*grouse_task_close)(void *h, const char *id, const char *state,
                                  const char *resolution);
        void (*grouse_task_snooze)(void *h, const char *id, const char *until,
                                   const char *reason);
        void (*grouse_task_react)(void *h, const char *id, const char *reaction);
        void (*grouse_decision_answer)(void *h, const char *id, const char *option);
        // What the user did with a row's prepared work (`used` | `dismissed`), quoting
        // the hash the card was drawn with.
        void (*grouse_prepared_decide)(void *h, const char *id, const char *content,
                                       const char *verdict);
        // The project slug thread chats are filed under (CONTRACT §3.6). Takes no
        // handle on purpose: it is a constant of the core's own list filter, and a
        // client that spelled it differently would file sessions nothing lists.
        char *(*grouse_assistant_project)(void);
        int (*grouse_run_summaries)(void *h);
        char *(*grouse_active_session_id)(void *h);
        char *(*grouse_sessions)(void *h);
        /// Which wire owns a display id: JSON `{"kind":"main"|"roam","label":"..."}`.
        char *(*grouse_session_owner)(void *h, const char *session_id);
        /// Every known session (main + roam peers) as a JSON `SessionSummary` array.
        char *(*grouse_all_sessions)(void *h);
        char *(*grouse_artifacts)(void *h, const char *session_id);
        void (*grouse_probe_active_runs)(void *h, const char *ids_json);
        char *(*grouse_transcript)(void *h);
        // rich item model (docs/TRANSCRIPT_MODEL.md)
        char *(*grouse_transcript_rich)(void *h);
        char *(*grouse_item)(void *h, const char *id);
        char *(*grouse_window)(void *h);
        void (*grouse_load_older)(void *h, unsigned int count);
        char *(*grouse_config)(void *h);
        // debug surface: the core's turn log + a chat's turn state. Plain text,
        // behind the UI's debug switch (both clients default it OFF).
        char *(*grouse_turn_log)(void *h);
        char *(*grouse_turn_diag)(void *h, const char *session_id);
        // roam
        void (*grouse_roam_connect)(void *h, const char *card, const char *label);
        void (*grouse_roam_disconnect)(void *h, const char *label);
        void (*grouse_roam_open_session)(void *h, const char *label, const char *session_id);
        void (*grouse_roam_new_session)(void *h, const char *label);
        void (*grouse_roam_new_session_cwd)(void *h, const char *label, const char *cwd);
        /// A peer's new chat in a mode (`grouse.mode`); the tag is written on THAT
        /// peer's session/new, so a roam chat can be a dev chat like a local one.
        void (*grouse_roam_new_session_with_mode)(void *h, const char *label,
                                                  const char *cwd, const char *mode);
        char *(*grouse_identity_generate)(void);
        char *(*grouse_identity_public_key)(const char *secret, char **out_err);
        char *(*grouse_card_fingerprint)(const char *card, char **out_err);
        void (*grouse_set_roam_identity)(void *h, const char *secret);
        // Roam card pins (ABI 20): JSON string / JSON object returns, freed with
        // grouse_string_free. Enroll/clear report failures via out_err.
        char *(*grouse_roam_card_pin)(void *h, const char *label);
        char *(*grouse_roam_card_pins)(void *h);
        void (*grouse_roam_card_pin_enroll)(void *h, const char *label,
                                            const char *fingerprint, char **out_err);
        void (*grouse_roam_card_pin_clear)(void *h, const char *label, char **out_err);
        // unstable intents
        void (*grouse_unstable_steer)(void *h, const char *text, const char *expected_run_id);
        void (*grouse_unstable_export_session)(void *h, const char *session_id);
        void (*grouse_unstable_session_info)(void *h, const char *id);
        void (*grouse_unstable_session_project)(void *h, const char *id, const char *project_id);
        void (*grouse_unstable_list_tools)(void *h, const char *session_id);
        void (*grouse_unstable_session_extensions_list)(void *h, const char *sid);
        void (*grouse_unstable_session_extensions_add)(void *h, const char *sid, const char *extension);
        void (*grouse_unstable_session_extensions_remove)(void *h, const char *sid, const char *name);
        void (*grouse_unstable_list_global_extensions)(void *h);
        // The extension catalog of the server that OWNS this chat (`config/extensions/list`
        // on the session's connection) — the PEER's catalog for a roam chat. The list above
        // always asks the main connection, which is the settings screen's defaults.
        void (*grouse_unstable_extension_catalog)(void *h, const char *sid);
        void (*grouse_unstable_set_extension_enabled)(void *h, const char *name, int enabled);
        void (*grouse_unstable_add_extension)(void *h, const char *extension, int enabled);
        void (*grouse_unstable_sources_list)(void *h, const char *source_type);
        void (*grouse_unstable_sources_create)(void *h, const char *source_type,
                                               const char *name, const char *description,
                                               const char *content);
        void (*grouse_unstable_sources_delete)(void *h, const char *source_type, const char *path);
        void (*grouse_unstable_sources_update)(void *h, const char *source_type, const char *path,
                                               const char *name, const char *description,
                                               const char *content);
        void (*grouse_unstable_config_read)(void *h, const char *key);
        void (*grouse_unstable_config_upsert)(void *h, const char *key, const char *value);
        // ABI 21: the config editor needs read-all, secret-aware reads/writes and a
        // remove intent. Replies still arrive on `on_config_value`; read-all lists
        // NON-secret keys only, so a secret key is only ever named by the caller.
        void (*grouse_unstable_config_read_all)(void *h);
        void (*grouse_unstable_config_read_ex)(void *h, const char *key, int is_secret);
        void (*grouse_unstable_config_upsert_ex)(void *h, const char *key,
                                                 const char *value, int is_secret);
        void (*grouse_unstable_config_remove)(void *h, const char *key, int is_secret);
        // Endpoint-addressed config (gh #49): "" is Main, otherwise a roam peer's label.
        // The per-endpoint advisor model lives on THAT server's config, so the editor must
        // address that server rather than whichever chat is on screen.
        /** One endpoint's provider inventory ("" is Main), for the per-endpoint advisor
         *  model picker. The answer arrives on a uniffi-only callback the desktop does not
         *  consume — declared so the ABI stays a mirror of the core's surface. */
        void (*grouse_unstable_providers_list_for)(void *h, const char *peer);
        void (*grouse_unstable_config_read_for)(void *h, const char *peer, const char *key,
                                                int is_secret);
        void (*grouse_unstable_config_upsert_for)(void *h, const char *peer, const char *key,
                                                  const char *value, int is_secret);
        void (*grouse_unstable_config_remove_for)(void *h, const char *peer, const char *key,
                                                  int is_secret);
        void (*grouse_unstable_supported_models)(void *h, const char *provider_id);
        void (*grouse_unstable_providers_list)(void *h);
        // Ask goose to refresh the saved provider inventory from each provider's live API,
        // then read it back (grouse#93). `_for` addresses one roam endpoint and answers on
        // its own peer callback. ABI 30.
        void (*grouse_unstable_providers_refresh)(void *h);
        void (*grouse_unstable_providers_refresh_for)(void *h, const char *peer);
        void (*grouse_unstable_recipes_list)(void *h);
        void (*grouse_unstable_recipes_schedule)(void *h, const char *id, const char *cron_schedule);
        void (*grouse_unstable_recipes_save)(void *h, const char *id, const char *recipe);
        void (*grouse_unstable_recipes_delete)(void *h, const char *id);
        void (*grouse_unstable_schedules_list)(void *h);
        void (*grouse_unstable_schedules_pause)(void *h, const char *schedule_id);
        void (*grouse_unstable_schedules_unpause)(void *h, const char *schedule_id);
        void (*grouse_unstable_schedules_run_now)(void *h, const char *schedule_id);
        void (*grouse_unstable_schedules_delete)(void *h, const char *schedule_id);
        void (*grouse_unstable_schedules_update)(void *h, const char *schedule_id, const char *cron);
        void (*grouse_unstable_working_dir_update)(void *h, const char *sid, const char *dir);
        /// Deprecated: always fails on on_tool_result (no extensionName).
        void (*grouse_unstable_tools_call)(void *h, const char *sid, const char *name, const char *args_json);
        void (*grouse_unstable_tools_call_named)(void *h, const char *sid,
                                                 const char *extension_name,
                                                 const char *name, const char *args_json);
        void (*grouse_unstable_resources_read)(void *h, const char *sid, const char *uri, const char *ext);
        /// ABI 20: the request id from on_recipe_params_request/elicitation_request
        /// is the first argument — answering the newest form by accident leaves
        /// the older server request waiting forever.
        void (*grouse_unstable_respond_recipe_params)(void *h, const char *request_id,
                                                      const char *action, const char *values_json);
        void (*grouse_unstable_respond_elicitation)(void *h, const char *request_id,
                                                    const char *action, const char *content_json);
        void (*grouse_respond_elicitation)(void *h, const char *request_id,
                                           const char *action, const char *content_json);
        /// What fills this session's context window if it were prompted right now; the
        /// answer rides `on_context_report` as raw JSON (ABI 13). Deliberately SILENT on a
        /// server older than goose 1.58 — that is a missing capability, not a fault.
        void (*grouse_unstable_context_report)(void *h, const char *session_id);
        /// Review every dev-session turn on a hidden session (the Dev settings switch).
        void (*grouse_set_advisor)(void *h, int on);
        /// Whether dev-session turns are reviewed.
        int (*grouse_advisor)(void *h);
        /// ABI 35: the versioned grouse-tools settings gate.
        void (*grouse_set_grouse_tools)(void *h, int on);
        int (*grouse_grouse_tools_enabled)(void *h);
        /// ABI 36: the opt-in project memory/instructions gate.
        void (*grouse_set_projects_enabled)(void *h, int on);
        int (*grouse_projects_enabled)(void *h);
        /// ABI 37: local project index for save-time fan-out.
        char *(*grouse_project_sessions)(void *h, const char *project_id);
        /// ABI 38: synchronous project tool call for desktop workers.
        char *(*grouse_unstable_project_tool_call)(void *h, const char *sid, const char *tool, const char *args_json);
        void (*grouse_apply_project_instructions)(void *h, const char *sid, const char *project_id);
        void (*grouse_unstable_install_grouse_tools_stdio)(void *h);
    };

    /// Process-scoped singleton. First call performs the dlopen + symbol
    /// resolve; returns nullptr if the core could not be loaded. A test may
    /// substitute a stub via setInstanceForTesting() BEFORE first use.
    static CoreBridge *instance();

    /// Test seam: install an alternate CoreBridge (subclass) in place of the
    /// dlopen singleton. Must be called before any CoreBridge::instance() user
    /// (e.g. before constructing a Manager) and only for the lifetime of the
    /// test. Pass nullptr to restore the real bridge.
    static void setInstanceForTesting(CoreBridge *bridge);

    /// The resolved C function table (never null after a successful load).
    virtual const AimsApi &api() const { return m_api; }

    /// The opaque core handle returned by `grouse_core_create`.
    virtual void *handle() const { return m_handle; }
    /** The low-level listener table; used together with handle(). */
    virtual const void *listener() const { return m_listener; }

    /// True when the core library resolved and a Core handle was created.
    virtual bool isAvailable() const { return m_handle != nullptr; }

    /// Set the QObject (the Manager) that bridge events are marshalled onto.
    /// All callbacks marshal to this object's thread via queued
    /// QMetaObject::invokeMethod; the object is used as the lifetime context,
    /// so pending events are dropped if it is destroyed.
    void setTarget(QObject *target) { m_target.store(target, std::memory_order_release); }

    /// Drop the target from the Manager's destructor, BEFORE Qt destroys it.
    /// Core callbacks run on another thread, so the pointer is atomic: without
    /// this hook a callback arriving during shutdown queues work against a
    /// half-destroyed Manager. marshal() drops callbacks once it sees nullptr.
    void clearTarget() { m_target.store(nullptr, std::memory_order_release); }

    QObject *target() const { return m_target.load(std::memory_order_acquire); }

    /// The opaque GrouseCoreListener table (reinterpret to the C struct).
    virtual void installListener();   // populates the static table and creates the core handle

    /// Paint the cached My Day board off the Qt main thread. `grouse_tasks_paint`
    /// reads a cache file and invokes on_tasks synchronously; calling it from a
    /// QML handler stalls a frame. The on_tasks event is already marshalled by
    /// this bridge, so the call itself belongs on a worker.
    void paintCachedTasksAsync() const;

    /// Take ownership of a malloc'd C string from the core, converting to
    /// QString and freeing via grouse_string_free.
    QString takeString(char *s) const;

protected:
    CoreBridge();
    ~CoreBridge();
    bool resolve();

    AimsApi m_api{};
    void *m_handle = nullptr;
    const void *m_listener = nullptr;
    std::atomic<QObject *> m_target{nullptr};
};

// ---------------------------------------------------------------------------
// The listener table (mirrors capi.rs `GrouseCoreListener` exactly).
// ---------------------------------------------------------------------------
extern "C" {
struct GrouseCoreListener {
    // -- stable --
    void (*on_status)(void *, const char *);
    void (*on_sessions)(void *, const char *);
    void (*on_item)(void *, const char *);
    void (*on_usage)(void *, long long, long long, double, const char *);
    void (*on_run_ended)(void *, const char *session_id, const char *stop_reason);
    void (*on_speak)(void *, const char *);
    void (*on_config)(void *, const char *);
    void (*on_permission_request)(void *, const char *);
    void (*on_session_touched)(void *, const char *, const char *, const char *);
    void (*on_projects)(void *, const char *);
    void (*on_roam_peer_status)(void *, const char *, const char *);
    void (*on_roam_sessions)(void *, const char *, const char *);
    void (*on_peer_new_session)(void *, const char *, const char *);
    void (*on_active_run)(void *, const char *, const char *);
    void (*on_commands)(void *, const char *);
    // -- unstable --
    void (*on_export)(void *, const char *);
    void (*on_recipe_params)(void *, const char *);
    void (*on_elicitation)(void *, const char *);
    void (*on_compaction_status)(void *, const char *);
    void (*on_message_usage)(void *, std::uint64_t, std::uint64_t, std::uint64_t, double);
    void (*on_unstable_usage)(void *, std::int64_t, std::int64_t, double);
    void (*on_app_resource)(void *, const char *, const char *);
    void (*on_recipes)(void *, const char *);
    void (*on_schedules)(void *, const char *);
    void (*on_unstable_projects)(void *, const char *);
    void (*on_skills)(void *, const char *);
    void (*on_tools)(void *, const char *, const char *);
    void (*on_extensions)(void *, const char *);
    void (*on_session_extensions)(void *, const char *, const char *);
    void (*on_config_value)(void *, const char *, const char *);
    void (*on_supported_models)(void *, const char *, const char *);
    void (*on_providers)(void *, const char *);
    void (*on_session_probe)(void *, const char *, const char *, long long);
    void (*on_tool_result)(void *, const char *, int);
    void (*on_error)(void *, const char *, const char *);
    // -- dictation (speech-to-text) --
    void (*on_dictation_config)(void *, const char *);
    void (*on_transcript)(void *, const char *);
    // A session open/resume FAILED and nothing was substituted (grouse#19):
    // (session_id, message). Appended last to match the core's table exactly —
    // every earlier slot keeps its offset.
    void (*on_session_open_failed)(void *, const char *, const char *);
    // The My Day tab's task lists (`{"open": [...], "done": [...], "errors": {...}}`),
    // ABI 6. Appended last for the same reason as `on_session_open_failed`.
    void (*on_tasks)(void *, const char *);
    // A full replay's progress: (session_id, loaded, total, done). `loaded`
    // counts messages ingested, `total` is the server's messageCount (0 when
    // unknown) — the Reload bar's two numbers. ABI 7.
    void (*on_replay_progress)(void *, const char *, long long, long long, int);
    // A shared file's download as JSON (`FileEvent`: progress / saved / failed),
    // keyed by the server-side path. Appended last; ABI 9.
    void (*on_file)(void *, const char *);
    // The conversation a thread's chat lives in — the reply to `grouse_open_thread`:
    // (label, session_id). The CLIENT opens it; the core deliberately does not.
    // Appended last; ABI 11.
    void (*on_thread_ready)(void *, const char *, const char *);
    // The extension CATALOG of the server that owns a chat: (session_id, extensions).
    // Same shape as `on_extensions` (the main connection's config.yaml); asked on the
    // chat's own connection, so a roam chat reports its PEER's catalog. Appended last;
    // ABI 12.
    void (*on_extension_catalog)(void *, const char *, const char *);
    // What fills the chat's context window if it were prompted now: (session_id, JSON).
    // Appended last; ABI 13.
    void (*on_context_report)(void *, const char *, const char *);
    // An area's timeline: (label, rows JSON). Appended last; ABI 14.
    void (*on_thread_timeline)(void *, const char *, const char *);
    // The surfacing-sensitivity readout, as the server's JSON. Appended last; ABI 15.
    void (*on_sensitivity)(void *, const char *);
    // The dev advisor's review of a turn: (session_id, text). Appended last; ABI 16.
    void (*on_advisor_report)(void *, const char *, const char *);
    // A session opened successfully and is now bound/displayed: (session_id).
    // The positive counterpart of on_session_open_failed; a paint or a Window is
    // NOT an open answer (background fills send those too). Appended last; ABI 18.
    void (*on_session_opened)(void *, const char *);
    // A server form with the reply key: (owner JSON, request id, form JSON).
    // Appended at the END; ABI 20 — the legacy single-payload slots above keep
    // their offsets and are no longer fired by the core.
    void (*on_recipe_params_request)(void *, const char *, const char *, const char *);
    // ABI 31 adds the form's display chat id (roam:<label>:<id> for a peer).
    void (*on_elicitation_request)(void *, const char *, const char *, const char *, const char *);
    // ONE endpoint's provider inventory: (peer label, entries JSON), the answer to
    // grouse_unstable_providers_list_for. Its own slot, never on_providers, so a
    // peer's answer cannot repaint the shared pickers. Appended at the END; ABI 26.
    void (*on_peer_providers)(void *, const char *, const char *);
    // Side-channel work in flight: (kind, count) (gh#121). Carried null on the
    // desktop — only Android holds a process for a review, so the slot exists
    // to keep the table's LAYOUT ABI-locked. Appended at the END; ABI 33.
    void (*on_hidden_work)(void *, const char *, int);
    // ABI 40: portable Core elicitation, serialized as ElicitationRequest JSON.
    void (*on_core_elicitation_request)(void *, const char *);
    // ABI 41: successful server-side session deletion.
    void (*on_core_session_deleted)(void *, const char *);
};
}
