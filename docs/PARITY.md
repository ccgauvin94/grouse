# Client parity — the ratchet

Grouse has one core and several UIs. The core is shared, so a *protocol* change
lands once; the **client-side rendering of it does not**. The phone reads uniffi
records, the desktop reads JSON, and neither compiler can see the other. That is
how `Item.files` shipped on the phone and did not exist on the desktop for a
release, with every test green: nothing was broken, the desktop simply had never
heard of the field.

This file is the ledger that makes that impossible to do quietly. Two rules:

1. **A surface the core exposes must be dispositioned by every active client.**
   Implemented (`yes:`), or deliberately not (`excluded:` with a reason). There
   is no third state — "nobody got to it" is not a disposition.
2. **A user-facing feature added to one client is a row here in the same
   commit.** If it is not in the core (pure chrome — a chip, a gesture, a tab),
   add it yourself as a `ui.*` row. The phone is not allowed to be ahead of the
   desktop, and the desktop is not allowed to be ahead of the phone.

## How it is enforced

`scripts/check-parity.py` (CI: `.github/workflows/parity.yml`, locally
`just parity`):

- **The inventory comes from the core, not from this file.**
  `core/grouse-core/src/surface.rs` enumerates every record field, transcript
  op, item kind and listener callback the clients render, and that module is
  itself compile-guarded: it destructures every guarded record (`Item`,
  `ToolCall`, `SubagentStep`, `UploadedFile`, `SessionSummary`, `ConfigOption`,
  `ConfigChoice`, `PermissionRequest`, `PermissionOption`, `ProjectSummary`,
  `ActiveWork`, `SessionOwner`) with **no `..` rest** and matches the enums
  (`TranscriptOp`, `ItemKind`, `PromptBlock`, `FileEvent`) with **no `_` arm**;
  `FileEvent`'s fields shared by all three variants have their own exhaustive
  destructuring guard. Adding a field or a variant breaks the core build until
  the new id is added to the inventory — which is the same list this ledger is
  checked against. A surface therefore cannot appear in the core without
  appearing here.
- **Every id needs a cell per client**, and the client columns must match the
  clients that actually have source in `clients/`. The day `clients/cli` gains a
  `Cargo.toml` and a `src/`, CI demands a column for it — a new client cannot
  slip in unratcheted.
- **`yes:` is evidence, not a claim.** The cell cites `file#token` (relative to
  that client's root, declared below) and the checker greps for the token OUTSIDE
  comments. Paths must be relative and may not use `..`; a commented-out call
  or a file outside the client root is not evidence. A rename in the client
  breaks its own row instead of silently retiring it.
- **`excluded:` moves a pinned counter.** `excluded = N` below must equal the
  number of excluded cells. Opting a client out of a surface is allowed — it is
  one line, in a diff, with a reason a reviewer reads. It is *not* allowed to
  happen by accident, and the number is the ratchet's teeth: it can be lowered
  any time for free, and raising it is a decision someone signs.

`LISTENER_EVENTS`/`LISTENER_SIGNATURES` and `UNSTABLE_LISTENER_SIGNATURES` in
`surface.rs` are the hand-kept lists (both listener traits have default bodies,
so an added `fn on_*` — or a changed payload type behind the same name —
compiles without noticing); the checker parses both traits out of `lib.rs` and
compares normalized signatures, so a C ABI trampoline built for an old payload
cannot pass parity by name alone. Only the first two are ledger ids; the
unstable signature list is an arity ratchet, not a client surface to dispose.

The checker tests itself: `python3 scripts/check-parity.py --self-test` feeds it
a missing row, a rotted row, a dead anchor, a traversal/absolute anchor, a
comment-only token, a changed callback signature, a placeholder exclusion and
both directions of pin drift, and fails if any of them stops being caught.

## Adding a feature

- **Core-driven** (a new field, op, kind or callback): the core build tells you
  the id exists. Add a row; for each client either implement it and cite the
  token, or write the exclusion.
- **Pure chrome**: add a `ui.*` row with an anchor in each client that has it.
  `ui.*` rows are free-form — the checker never asks for one, because no
  compiler knows your chip exists. They are the part of this ledger that relies
  on the reviewer, and they are why the rule above is a policy and not a test.

## The ledger

Anchors are `file#token`; `+` joins more than one (all must resolve). Roots:

android root = clients/android/app/src/main/java/id/gauvin/grouse
desktop root = clients/desktop

Some core-backed behaviour is outside `surface.rs`'s compile-guarded inventory —
the notification records and the roam card-pin getters are not macro-enumerated
fields. It is still user-visible, so it is ratcheted here as free-form `ui.*` rows
with the same evidence and exclusion rules as any other row.

excluded = 38

| surface | android | desktop |
|---|---|---|
| `item.id` | yes: ConnectionManager.kt#item.id | yes: src/manager.cpp#value(QStringLiteral("id")) |
| `item.kind` | yes: ConnectionManager.kt#item.kind | yes: src/manager.cpp#value(QStringLiteral("kind")) |
| `item.text` | yes: ConnectionManager.kt#item.text | yes: src/transcriptprojection.cpp#value(QStringLiteral("text")) |
| `item.detail` | yes: ConnectionManager.kt#item.detail | yes: src/transcriptprojection.cpp#value(QStringLiteral("detail")) |
| `item.output` | yes: ConnectionManager.kt#item.output | yes: src/transcriptprojection.cpp#value(QStringLiteral("output")) |
| `item.status` | yes: ConnectionManager.kt#item.status | yes: src/transcriptprojection.cpp#value(QStringLiteral("status")) |
| `item.app_key` | yes: ConnectionManager.kt#item.appKey | yes: src/transcriptprojection.cpp#value(QStringLiteral("app_key")) |
| `item.calls` | yes: ConnectionManager.kt#item.calls | yes: src/transcriptprojection.cpp#value(QStringLiteral("calls")) |
| `item.thought` | yes: ConnectionManager.kt#item.thought | yes: src/transcriptprojection.cpp#value(QStringLiteral("thought")) |
| `item.summary` | yes: ConnectionManager.kt#item.summary | yes: src/manager.cpp#value(QStringLiteral("summary")) |
| `item.steps` | yes: ConnectionManager.kt#item.steps | yes: src/transcriptprojection.cpp#value(QStringLiteral("steps")) |
| `item.attachments` | yes: ConnectionManager.kt#item.attachments | yes: src/transcriptprojection.cpp#value(QStringLiteral("attachments")) |
| `item.files` | yes: ConnectionManager.kt#item.files | yes: src/transcriptprojection.cpp#value(QStringLiteral("files")) |
| `item.images` | yes: ConnectionManager.kt#item.images | yes: src/transcriptprojection.cpp#value(QStringLiteral("images")) |
| `item.message_id` | excluded: clients key rows on `id`; the server id is core-internal merge state | excluded: same — the row model keys on `id`, never on the server's message id |
| `item.seq` | yes: ConnectionManager.kt#item.seq | yes: src/transcriptprojection.cpp#value(QStringLiteral("seq")) |
| `item.created` | excluded: the area TIMELINE is its consumer (it places chat rows against My Day cards and actions); no chat row prints a date yet, and the field is additive so a client may ignore it | excluded: same — nothing on the desktop chat surface dates a row |
| `item.card` | yes: ConnectionManager.kt#card = item.card | yes: src/transcriptprojection.cpp#value(QStringLiteral("card")) |
| `work.id` | yes: ChatScreen.kt#key = { "active-${it.id}" } | yes: ui/ChatSidePanel.qml#modelData.id |
| `work.title` | yes: ChatScreen.kt#lane.title | yes: ui/ChatSidePanel.qml#modelData.title |
| `work.detail` | yes: ChatScreen.kt#lane.detail | yes: ui/ChatSidePanel.qml#modelData.detail |
| `work.status` | excluded: the TOOL CALL's lifecycle, and a delegate's call completes its ack in a second — the badge prints `work.outcome` instead (2026-11-13) | excluded: same — `status` is what made the panel say "done" for a running sub-agent |
| `work.running` | yes: ChatScreen.kt#lane.running | yes: ui/ChatSidePanel.qml#modelData.running |
| `work.outcome` | yes: ChatScreen.kt#lane.outcome | yes: ui/ChatSidePanel.qml#modelData.outcome |
| `work.subagent` | yes: ChatScreen.kt#lane.subagent | yes: ui/ChatSidePanel.qml#modelData.subagent |
| `work.steps` | yes: ChatScreen.kt#lane.steps | yes: ui/ChatSidePanel.qml#modelData.steps |
| `call.id` | yes: ConnectionManager.kt#c.id | yes: src/transcriptprojection.cpp#c.value("id") |
| `call.title` | yes: ConnectionManager.kt#c.title | yes: src/transcriptprojection.cpp#c.value("title") |
| `call.detail` | yes: ConnectionManager.kt#c.detail | yes: src/transcriptprojection.cpp#c.value("detail") |
| `call.output` | yes: ConnectionManager.kt#c.output | yes: src/transcriptprojection.cpp#c.value("output") |
| `call.status` | yes: ConnectionManager.kt#c.status | yes: src/transcriptprojection.cpp#c.value("status") |
| `call.thought` | yes: ConnectionManager.kt#c.thought | yes: src/transcriptprojection.cpp#c.value("thought") |
| `call.seq` | yes: ConnectionManager.kt#c.seq | excluded: the desktop paints a group's calls in core order, which is already seq order |
| `call.steps` | yes: ConnectionManager.kt#c.steps | yes: src/transcriptprojection.cpp#c.value("steps") |
| `step.name` | yes: Bubbles.kt#step.name | yes: src/transcriptprojection.cpp#s.value(QStringLiteral("name")) |
| `step.detail` | yes: Bubbles.kt#step.detail | yes: src/transcriptprojection.cpp#s.value(QStringLiteral("detail")) |
| `file.name` | yes: ConnectionManager.kt#AttachedFile(it.name | yes: src/transcriptprojection.cpp#o.value(QStringLiteral("name")) |
| `file.mime` | yes: ConnectionManager.kt#it.mime | yes: src/transcriptprojection.cpp#o.value(QStringLiteral("mime")) |
| `file.bytes` | yes: ConnectionManager.kt#it.bytes | yes: src/transcriptprojection.cpp#o.value(QStringLiteral("bytes")) |
| `file.path` | excluded: a server-side path — clients show the file, never address it | excluded: same; the desktop reads name/mime/bytes off the record only |
| `file.sha256` | excluded: content identity belongs to the core and the server, not the UI | excluded: same reasoning — the desktop never hashes a file it did not upload |
| `session.id` | yes: Wire.kt#sessionId = id | yes: src/manager.cpp#o.value("id") |
| `session.title` | yes: Wire.kt#title = title | yes: src/manager.cpp#o.value("title") |
| `session.updated_at` | yes: Wire.kt#updatedAt = updatedAt | yes: src/manager.cpp#o.value("updated_at") |
| `session.last_message_snippet` | yes: Wire.kt#lastMessageSnippet.orEmpty() | yes: src/manager.cpp#o.value("last_message_snippet") |
| `session.project_id` | yes: Wire.kt#projectId = projectId | yes: src/manager.cpp#o.value("project_id") |
| `session.message_count` | yes: Wire.kt#messageCount = messageCount.toInt() | yes: src/manager.cpp#o.value("message_count") |
| `session.model` | yes: Wire.kt#model = model | excluded: the sidebar shows title, snippet and mode but never a per-session model; the model picker reads ConfigOption instead |
| `session.has_recipe` | yes: Wire.kt#hasRecipe = hasRecipe | yes: src/manager.cpp#o.value("has_recipe") |
| `session.has_new` | yes: Wire.kt#hasNew = hasNew | excluded: no green-dot state in the desktop sidebar model; a staged chat is not marked there |
| `session.mode` | yes: Wire.kt#mode = mode.orEmpty() | yes: src/manager.cpp#o.value("mode") |
| `session.archived` | yes: Wire.kt#archived = archived | yes: src/manager.cpp#o.value("archived") |
| `session.cached` | yes: Drawer.kt#cached | yes: src/manager.cpp#cached |
| `owner.kind` | yes: ConnectionManager.kt#classifyOwner(kind: String?, label: String?) | yes: src/manager.cpp#grouse_session_owner |
| `owner.label` | yes: ConnectionManager.kt#classifyOwner(kind: String?, label: String?) | yes: src/manager.cpp#grouse_session_owner |
| `config.id` | yes: Wire.kt#id = id | yes: src/manager.cpp#o.value("id").toString() |
| `config.value` | yes: Wire.kt#currentValue = value | yes: src/manager.cpp#o.value("value").toString() |
| `config.name` | yes: Wire.kt#name = name | yes: src/manager.cpp#{"name", o.value("name").toString()} |
| `config.kind` | yes: Wire.kt#kind = kind | yes: src/manager.cpp#o.value("kind") |
| `config.choices` | yes: Wire.kt#choices = choices.map | yes: src/manager.cpp#o.value("choices").toArray() |
| `choice.value` | yes: Wire.kt#Choice(it.value, it.name) | yes: src/manager.cpp#co.value("value") |
| `choice.name` | yes: Wire.kt#Choice(it.value, it.name) | yes: src/manager.cpp#co.value("name") |
| `permission.tool_call_id` | yes: ConnectionManager.kt#request.toolCallId | yes: src/coreapi.cpp#req.value("tool_call_id") |
| `permission.title` | yes: ConnectionManager.kt#request.title | yes: src/manager.cpp#req.value("title") |
| `permission.detail` | yes: ConnectionManager.kt#request.detail | yes: src/coreapi.cpp#req.value("detail") |
| `permission.options` | yes: ConnectionManager.kt#request.options.map | yes: src/coreapi.cpp#req.value("options").toArray() |
| `permission.session_id` | yes: ConnectionManager.kt#sessionId = request.sessionId | yes: src/coreapi.cpp#req.value("session_id") |
| `permission.owner` | yes: ConnectionManager.kt#owner = request.owner | yes: src/coreapi.cpp#req.value("owner") |
| `elicitation.owner` | yes: ConnectionManager.kt#request.owner | yes: src/manager.cpp#request.value("owner") |
| `elicitation.request_id` | yes: ConnectionManager.kt#request.requestId | yes: src/manager.cpp#request.value("requestId") |
| `elicitation.schema` | yes: ConnectionManager.kt#request.schema | yes: src/manager.cpp#request.value("schema") |
| `elicitation.session_id` | yes: ConnectionManager.kt#request.sessionId | yes: src/manager.cpp#request.value("sessionId") |
| `permission_option.option_id` | yes: ConnectionManager.kt#it.optionId | yes: src/coreapi.cpp#oo.value("option_id") |
| `permission_option.name` | yes: ConnectionManager.kt#it.name | yes: src/coreapi.cpp#oo.value("name") |
| `permission_option.kind` | yes: ConnectionManager.kt#it.kind | yes: src/coreapi.cpp#oo.value("kind") |
| `project.path` | yes: Wire.kt#path = path | yes: src/manager.cpp#o.value("path").toString() |
| `project.name` | yes: Wire.kt#name = name | yes: src/manager.cpp#o.value("name").toString() |
| `project.description` | yes: Wire.kt#description = description.orEmpty() | yes: src/manager.cpp#o.value("description").toString() |
| `prompt_block.Text` | yes: ConnectionManager.kt#PromptBlock.Text(text) | yes: src/coreapi.cpp#QJsonObject{{"Text" |
| `prompt_block.Image` | yes: ConnectionManager.kt#PromptBlock.Image(img.mimeType | yes: src/coreapi.cpp#QJsonObject{{"Image" |
| `prompt_block.Resource` | excluded: the phone never builds a blob Resource block; goose drops it, so files go through sendPromptWithFiles and the core appends the link itself | yes: src/coreapi.cpp#QJsonObject{{"Resource" |
| `prompt_block.Link` | yes: ConnectionManager.kt#core.sendPromptWithFiles | yes: src/corebridge.cpp#grouse_send_prompt_with_paths |
| `file_event.Progress` | yes: ConnectionManager.kt#FileEvent.Progress | yes: ui/ChatPage.qml#ev.Progress !== undefined |
| `file_event.Saved` | yes: ConnectionManager.kt#FileEvent.Saved | yes: ui/ChatPage.qml#ev.Saved !== undefined |
| `file_event.Failed` | yes: ConnectionManager.kt#FileEvent.Failed | yes: ui/ChatPage.qml#ev.Failed !== undefined |
| `file_event.session_id` | yes: ConnectionManager.kt#event.sessionId | yes: src/transcriptprojection.cpp#value(QStringLiteral("session_id")) |
| `file_event.request_id` | excluded: the core sends an empty request id until the wire has a per-fetch correlation id, so there is nothing for the phone to key or show | excluded: same — the field is reserved in the payload, but the core emits an empty string for every fetch today |
| `op.Reset` | yes: ConnectionManager.kt#TranscriptOp.Reset | yes: src/transcriptprojection.cpp#QStringLiteral("Reset") |
| `op.Upsert` | yes: ConnectionManager.kt#TranscriptOp.Upsert | yes: src/transcriptprojection.cpp#QStringLiteral("Upsert") |
| `op.AppendText` | yes: ConnectionManager.kt#TranscriptOp.AppendText | yes: src/transcriptprojection.cpp#QStringLiteral("AppendText") |
| `op.AppendOutput` | yes: ConnectionManager.kt#TranscriptOp.AppendOutput | yes: src/transcriptprojection.cpp#QStringLiteral("AppendOutput") |
| `op.Remove` | yes: ConnectionManager.kt#TranscriptOp.Remove | yes: src/transcriptprojection.cpp#QStringLiteral("Remove") |
| `op.Window` | yes: ConnectionManager.kt#TranscriptOp.Window | yes: src/transcriptprojection.cpp#QStringLiteral("Window") |
| `window.oldest_id` | yes: ConnectionManager.kt#op.oldestId | yes: src/transcriptprojection.cpp#oldest_id |
| `window.newest_id` | excluded: the clients page backward from oldest_id and do not render newest_id | excluded: the desktop likewise pages from oldest_id and does not render newest_id |
| `window.has_older` | yes: ConnectionManager.kt#itemHasOlder | yes: src/manager.h#itemHasOlder |
| `window.cached` | yes: ConnectionManager.kt#itemCached | yes: src/manager.h#itemCached |
| `kind.User` | yes: ConnectionManager.kt#ItemKind.USER | yes: src/transcriptprojection.cpp#QLatin1String("User") |
| `kind.Agent` | yes: ConnectionManager.kt#ItemKind.AGENT | yes: src/transcriptprojection.cpp#QStringLiteral("agent") |
| `kind.Thought` | yes: ConnectionManager.kt#ItemKind.THOUGHT | yes: src/transcriptprojection.cpp#QLatin1String("Thought") |
| `kind.Tool` | yes: ConnectionManager.kt#ItemKind.TOOL | yes: src/transcriptprojection.cpp#QLatin1String("Tool") |
| `kind.ToolGroup` | yes: ConnectionManager.kt#ItemKind.TOOL_GROUP | yes: src/transcriptprojection.cpp#QLatin1String("ToolGroup") |
| `kind.Chart` | yes: ConnectionManager.kt#ItemKind.CHART | yes: src/transcriptprojection.cpp#QLatin1String("Chart") |
| `kind.McpApp` | yes: ConnectionManager.kt#ItemKind.MCP_APP | yes: src/transcriptprojection.cpp#QLatin1String("McpApp") |
| `kind.Error` | yes: ConnectionManager.kt#ItemKind.ERROR | yes: src/transcriptprojection.cpp#QLatin1String("Error") |
| `kind.Advisor` | yes: Dtos.kt#ItemKind.ADVISOR -> "advisor" | yes: src/transcriptprojection.cpp#QLatin1String("Advisor") |
| `listener.on_status` | yes: ConnectionManager.kt#override fun onStatus | yes: src/corebridge.cpp#cb_on_status |
| `listener.on_sessions` | yes: ConnectionManager.kt#override fun onSessions | yes: src/corebridge.cpp#cb_on_sessions |
| `listener.on_item` | yes: ConnectionManager.kt#override fun onItem | yes: src/corebridge.cpp#cb_on_item |
| `listener.on_usage` | yes: ConnectionManager.kt#override fun onUsage | yes: src/corebridge.cpp#cb_on_usage |
| `listener.on_run_ended` | yes: ConnectionManager.kt#override fun onRunEnded | yes: src/corebridge.cpp#cb_on_run_ended |
| `listener.on_speak` | yes: ConnectionManager.kt#override fun onSpeak | excluded: `cb_on_speak` accepts and drops the chunk — the desktop has no TTS engine yet |
| `listener.on_config` | yes: ConnectionManager.kt#override fun onConfig | yes: src/corebridge.cpp#cb_on_config |
| `listener.on_permission_request` | yes: ConnectionManager.kt#override fun onPermissionRequest | yes: src/corebridge.cpp#cb_on_permission |
| `listener.on_elicitation_request` | yes: ConnectionManager.kt#override fun onElicitationRequest | yes: src/corebridge.cpp#cb_on_core_elicitation_request |
| `listener.on_session_deleted` | yes: ConnectionManager.kt#override fun onSessionDeleted | yes: src/corebridge.cpp#cb_on_core_session_deleted |
| `listener.on_session_touched` | yes: ConnectionManager.kt#override fun onSessionTouched | yes: src/corebridge.cpp#cb_on_session_touched |
| `listener.on_projects` | yes: ConnectionManager.kt#override fun onProjects | yes: src/corebridge.cpp#cb_on_projects |
| `listener.on_roam_peer_status` | yes: ConnectionManager.kt#override fun onRoamPeerStatus | yes: src/corebridge.cpp#cb_on_roam_peer_status |
| `listener.on_roam_sessions` | yes: ConnectionManager.kt#override fun onRoamSessions | yes: src/corebridge.cpp#cb_on_roam_sessions |
| `listener.on_peer_new_session` | yes: ConnectionManager.kt#override fun onPeerNewSession | yes: src/corebridge.cpp#cb_on_peer_new_session |
| `listener.on_active_run` | yes: ConnectionManager.kt#override fun onActiveRun | yes: src/corebridge.cpp#cb_on_active_run |
| `listener.on_commands` | yes: ConnectionManager.kt#override fun onCommands | yes: src/corebridge.cpp#cb_on_commands |
| `listener.on_session_open_failed` | yes: ConnectionManager.kt#override fun onSessionOpenFailed | yes: src/corebridge.cpp#cb_on_session_open_failed |
| `listener.on_session_opened` | yes: ConnectionManager.kt#override fun onSessionOpened | yes: src/corebridge.cpp#cb_on_session_opened |
| `listener.on_tasks` | yes: ConnectionManager.kt#override fun onTasks | yes: src/corebridge.cpp#cb_on_tasks |
| `listener.on_thread_ready` | yes: ConnectionManager.kt#override fun onThreadReady | yes: src/corebridge.cpp#cb_on_thread_ready |
| `listener.on_replay_progress` | yes: ConnectionManager.kt#override fun onReplayProgress | yes: src/corebridge.cpp#cb_on_replay_progress |
| `kind.File` | yes: ConnectionManager.kt#ItemKind.FILE | yes: src/transcriptprojection.cpp#QLatin1String("File") |
| `listener.on_file` | yes: ConnectionManager.kt#override fun onFile | yes: src/corebridge.cpp#cb_on_file |
| `listener.on_thread_timeline` | yes: ConnectionManager.kt#override fun onThreadTimeline | excluded: no desktop timeline surface yet — the C ABI slot and trampoline are in, the corebridge wiring is not |
| `listener.on_sensitivity` | yes: ConnectionManager.kt#override fun onSensitivity | excluded: no desktop sensitivity surface yet — the knob is per-board and the desktop has no My Day strip to put it on |
| `listener.on_advisor_report` | yes: ConnectionManager.kt#override fun onAdvisorReport | yes: src/corebridge.cpp#cb_on_advisor_report |
| `listener.on_hidden_work` | yes: ConnectionManager.kt#override fun onHiddenWork | excluded: the desktop never holds a process for a review, so the callback is a no-op there; the slot is carried null (`cb_on_peer_providers` is the last wired one) |
| `note.severity` | yes: ConnectionManager.kt#data class AdvisorNote | yes: src/manager.cpp#coreOnAdvisorReport |
| `note.text` | yes: ConnectionManager.kt#data class AdvisorNote | yes: src/manager.cpp#coreOnAdvisorReport |
| `slash_command.name` | yes: ChatComposer.kt#cmd.name | yes: ui/ChatPage.qml#modelData.name |
| `slash_command.description` | yes: ChatComposer.kt#cmd.description | yes: ui/ChatPage.qml#modelData.description |
| `slash_command.hint` | yes: ChatComposer.kt#cmd.hint | yes: ui/ChatPage.qml#modelData.hint |
| `artifact.name` | yes: Drawer.kt#art.name | yes: ui/ArtifactsDialog.qml#modelData.name |
| `artifact.mime` | yes: Drawer.kt#art.mime | yes: src/manager.cpp#value(QStringLiteral("mime")) |
| `artifact.bytes` | yes: Drawer.kt#art.bytes | yes: ui/ArtifactsDialog.qml#modelData.bytes |
| `artifact.path` | yes: Drawer.kt#art.path | yes: src/manager.cpp#value(QStringLiteral("path")) |
| `artifact.sha256` | yes: Drawer.kt#art.sha256 | yes: src/manager.cpp#value(QStringLiteral("sha256")) |
| `artifact.kind` | yes: Drawer.kt#art.kind | yes: ui/ArtifactsDialog.qml#modelData.kind |
| `artifact.item_id` | yes: Drawer.kt#it.itemId | yes: src/manager.cpp#value(QStringLiteral("item_id")) |
| `artifact.seq` | yes: Drawer.kt#it.seq | yes: src/manager.cpp#value(QStringLiteral("seq")) |
| `artifact.preview` | excluded: no inline image preview on the phone yet — images are listed by name and size; the transcript's own image rows still render them | yes: ui/ArtifactsDialog.qml#modelData.preview |
| `ui.chat-file-card` | yes: ChatScreen.kt#fun SharedFileRow | yes: ui/FileCard.qml#objectName: "cardName" |
| `ui.fileInlineImage` | yes: Files.kt#fun isInlineImage | yes: ui/ImageCard.qml#objectName: "cardImage" |
| `ui.chat-attachment-card` | yes: Files.kt#AttachmentCard | yes: ui/AttachmentCard.qml#objectName: "cardName" |
| `ui.my-day` | yes: MyDayScreen.kt#MyDayScreen | yes: ui/MyDayPage.qml#objectName: "myDayCardBody" |
| `ui.chat-kind-icon` | yes: Drawer.kt#contentDescription = "chat session" | yes: ui/main.qml#qrc:/icons/chat-symbolic.svg |
| `ui.chat-work-panel` | yes: ChatScreen.kt#fun ActivitySheet | yes: ui/ChatSidePanel.qml#objectName: "workList" |
| `ui.chat-work-count` | yes: ChatScreen.kt#fun BackgroundTasksCount | yes: ui/ChatSidePanel.qml#property int count |
| `ui.context-breakdown` | yes: ChatScreen.kt#fun ContextBreakdown | yes: ui/ContextBreakdown.qml#function categoryLabel |
| `ui.my-day-lazy-cache` | yes: ConnectionManager.kt#fun paintTasks | yes: src/manager.cpp#void Manager::paintCachedTasks |
| `ui.my-day-thread-chat` | yes: ConnectionManager.kt#fun openThreadChat | yes: src/manager.cpp#grouse_open_thread |
| `ui.chat-scroll-pinned` | yes: ChatScreen.kt#var follow by remember | yes: ui/ChatPage.qml#function pinToEnd |
| `ui.chat-stream-hold` | yes: ChatTranscript.kt#var heldStream | excluded: the desktop has no frozen streamed row; pinToEnd only scrolls at bounded intervals while the bubble is rewritten in place, so it is not a hold |
| `ui.chat-stream-markdown` | yes: Bubbles.kt#fun settledParagraphEnd | excluded: the desktop streams the reply as plain text and re-parses rich text once at finalize (ui/ChatPage.qml) — its own answer to the same per-token cost |
| `ui.tools-sheet-catalog` | yes: ConnectionManager.kt#fun onExtensionCatalog | yes: src/manager.cpp#void Manager::coreOnExtensionCatalog |
| `ui.dev-mode` | yes: Drawer.kt#ic_dev_mode+ConnectionManager.kt#fun newRoamSession | yes: ui/main.qml#newChatInMode+ui/main.qml#dev-mode-symbolic |
| `ui.advisor` | yes: ChatScreen.kt#fun AdvisorInStreamRow+SettingsScreens.kt#Review each dev turn | yes: ui/ChatPage.qml#advisorRow+ui/SettingsDialog.qml#advisorBox |
| `ui.push-reply-target` | yes: Push.kt#validatedPushSession | excluded: desktop notifications are show-only — Notifier::send has no Reply action — so no push id is ever routed into a chat |
| `ui.features-boundary` | yes: SettingsScreens.kt#Grouse features+ConnectionManager.kt#fun setFeatures | yes: ui/SettingsDialog.qml#featuresBox+src/manager.cpp#syncFeaturesToCore |
| `ui.assistant-subswitch` | yes: SettingsScreens.kt#Assistant (My Day and threads)+ConnectionManager.kt#setAssistantStack | yes: ui/SettingsDialog.qml#assistantStackBox+src/manager.cpp#syncAssistantStackToCore |
| `ui.grouse-tools-contract` | yes: SettingsScreens.kt#Grouse tools (files, push, My Day)+SettingsScreens.kt#fun GrouseToolsInstallDialog+ConnectionManager.kt#fun installGrouseToolsStdio | yes: ui/SettingsDialog.qml#grouseToolsBox+ui/GrouseToolsInstallDialog.qml#Install stdio on this Goose server+src/manager.cpp#void Manager::installGrouseToolsStdio |
| `ui.push-armed-owner` | excluded: the phone accepts a turn target only when it is a known session and the exact id it armed (validatedPushSession), so no sender-chosen roam label can become a destination | excluded: a single-client desktop announces live turns and never routes a push id to a wire, so no roam owner declaration is used |
| `ui.roam-card-pin` | excluded: the core pins the saved card on every dial; the phone shows the computed fingerprint but has no pin-view or re-enroll UI, so the getter/enroll/clear calls have no consumer | yes: ui/ChatPage.qml#roamPinDialog + ui/ChatPage.qml#clearRoamCardPin + ui/main.qml#roamEndpointMenu |
| `ui.goose-config` | yes: GooseConfigScreens.kt#fun GooseConfigScreen+ConnectionManager.kt#fun refreshGooseConfig | yes: ui/GooseConfigDialog.qml#function refreshGooseConfig()+src/manager.cpp#void Manager::refreshGooseConfig |
| `ui.voice-conversation` | yes: Voice.kt#class VoiceLoop+ConnectionManager.kt#fun startConversation | excluded: desktop has no microphone capture, dictation intent or TTS engine; voice stays a phone-only surface and the C ABI slots remain no-ops |
| `ui.chat-archive-restore` | yes: Drawer.kt#Icons.Filled.Unarchive | yes: ui/main.qml#Restore from archive+src/sessionlistmodel.cpp#ArchivedRole |
| `ui.chat-drafts-per-session` | excluded: the phone keeps ONE composer draft on the ConnectionManager (only newChat clears it), so a line typed in one chat is still in the box after another is opened — the same gap the desktop closed on 2026-11-30, not a deliberate difference; closing it is a phone change | yes: ui/ChatPage.qml#property var draftText+ui/ChatPage.qml#draftFiles |
| `ui.chat-keyboard-nav` | excluded: a touch-first client; the drawer has no cross-row key navigation, only Compose focus order within a screen | yes: ui/main.qml#function moveKeyboardRow+ui/ChatPage.qml#forceActiveFocus() |
| `ui.chat-raw-output-copy` | excluded: tool output renders as plain Text with no copy gesture — the phone's SelectionContainer covers bubble markdown and the catalog, not a tool call's output | yes: ui/ChatPage.qml#Copy output+ui/ChatPage.qml#Copy this error |
| `ui.model-picker` | yes: SettingsScreens.kt#internal fun ModelSheet | yes: ui/ModelPickerDialog.qml#function providerName+ui/ChatPage.qml#modelPicker |
| `ui.boolean-config-options` | yes: SettingsScreens.kt#SettingsSwitchRow | yes: ui/ModelPickerDialog.qml#booleanOptions |
| `ui.recipe-model-picker` | yes: RecipeScreens.kt#private fun RecipeModelSheet | yes: ui/RecipesDialog.qml#function modelChoicesFor |
| `ui.advisor-model-picker` | yes: SettingsScreens.kt#internal fun AdvisorModelSheet | yes: ui/AdvisorModelDialog.qml#function usableProviders+ui/SettingsDialog.qml#advisorModelDialog |
| `ui.advisor-model-endpoint` | yes: RoamScreens.kt#peer = label | yes: ui/main.qml#peerAdvisorDialog.openFor |
| `ui.new-chat-kind-toggle` | yes: Drawer.kt#var devMode by remember | yes: ui/main.qml#root.newChatDevMode |
| `ui.steer-pending` | yes: ChatScreen.kt#q.steering -> "steering this turn…" | yes: ui/ChatPage.qml#text: qsTr("steering…") |
| `ui.orphan-chat-fallback` | yes: Drawer.kt#val orphanChats | yes: src/sessionlistmodel.cpp#groups.take(key) |
| `ui.my-day-decision` | yes: MyDayScreen.kt#decision.state == "open" | yes: ui/MyDayPage.qml#Mgr.answerDecision |
| `ui.my-day-prepared` | yes: MyDayScreen.kt#fun PreparedBlock | yes: ui/MyDayPage.qml#Mgr.decidePrepared |
| `ui.my-day-waiting` | yes: MyDayScreen.kt#fun waitingLabel | yes: src/myday.cpp#waiting on them since |
| `ui.chat-card` | yes: Cards.kt#fun CardRow | yes: ui/CardBubble.qml#function rowFor |
| `ui.chat-card-collapse` | yes: Cards.kt#cardAllItemsClosed | yes: ui/CardBubble.qml#readonly property bool stale |
| `ui.issue-chat` | yes: ConnectionManager.kt#core.openIssue | yes: src/manager.cpp#grouse_open_issue |
| `ui.new-issue` | yes: MyDayScreen.kt#cm.newIssue | yes: ui/MyDayPage.qml#Mgr.newIssue |
| `ui.prepared-send` | yes: MyDayScreen.kt#onVerdict("send") | yes: ui/SendDialog.qml#Mgr.sendPrepared |
| `ui.assistant-board` | yes: AssistantBoard.kt#boardSummary | yes: ui/AssistantBoard.qml#Mgr.openMyDay |
| `ui.ca-cert` | yes: ConnectScreens.kt#cm.store.caCertPem | yes: ui/SettingsDialog.qml#caCertDialog |
| `ui.drawer-search` | yes: Drawer.kt#fun DrawerSearchField | yes: ui/main.qml#Mgr.sessionsModel.setFilter |
| `ui.vision-warning` | yes: ChatScreen.kt#showVisionWarn = true | yes: ui/ChatPage.qml#visionWarnDialog.open() |
| `ui.assistant-briefing-health` | yes: ChatTopBar.kt#briefingHealthy | excluded: the dot reads the PHONE's own record of briefings it received by push; the desktop receives no push from the assistant scheduler, so it has no age to draw — a made-up green would be worse than none |
| `ui.chat-unread-dot` | yes: ConnectionManager.kt#hasNew = it.hasNew | excluded: the desktop announces an idle chat's activity with a window notification instead of a sidebar dot (Mgr.fireEvent), and its session model carries no unread role |
| `ui.roam-key-qr` | yes: RoamScreens.kt#DeviceQr | excluded: the desktop stack has no QR encoder and no camera; the key travels as the card text plus Copy (the same string the QR encodes) |
| `ui.pending-request-routing` | yes: MainActivity.kt#private fun PendingRequestBanner+ConnectionManager.kt#internal fun requestSurfacesInline | yes: ui/main.qml#function syncPendingRequests+src/manager.cpp#QString Manager::permissionSessionId |
| `ui.elicitation-description` | yes: ConnectionManager.kt#schema["description"] + ChatScreen.kt#optionDescription | yes: ui/FormDialog.qml#function optionDescription |
| `ui.side-panel-resize` | excluded: the phone has no docked per-chat side panel; context, tools and activity are separate surfaces there | yes: ui/ChatSidePanel.qml#function adjustedWeights+src/settingsstore.cpp#QVariantMap SettingsStore::panelSectionWeights |
| `ui.pane-width-memory` | excluded: the phone's sessions live in a full-width drawer with no resizable pane to remember | yes: ui/main.qml#Mgr.setSidebarWidth+ui/ChatPage.qml#Mgr.setSidePanelWidth |
| `ui.endpoint-capability-degradation` | yes: ConnectionManager.kt#capabilitiesByEndpoint+Drawer.kt#gooseAvailable+ChatScreen.kt#gooseAvailable | yes: ui/main.qml#Mgr.endpointCapabilities+ui/ChatPage.qml#Mgr.endpointCapabilities+src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.goose_support` | yes: ConnectionManager.kt#gooseSupported | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.session_list` | yes: ConnectionManager.kt#capabilitiesForSession+Drawer.kt#historyAvailable | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.load_session` | yes: ConnectionManager.kt#capabilitiesForSession+ChatTranscript.kt#loadSession | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.session_delete` | yes: ConnectionManager.kt#sessionDelete+Drawer.kt#canDelete | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.protocol_version` | yes: ConnectionManager.kt#capabilitiesByEndpoint | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.agent_name` | yes: ConnectionManager.kt#capabilitiesByEndpoint | yes: src/manager.cpp#Manager::endpointCapabilities |
| `capabilities.agent_version` | yes: ConnectionManager.kt#capabilitiesByEndpoint | yes: src/manager.cpp#Manager::endpointCapabilities |
