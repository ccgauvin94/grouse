import AppKit
import Foundation
import SwiftUI
import GrouseCore

/// Everything the UI talks to: one `Core`, the published state it produces, and the
/// intents the views fire. There is no protocol logic here — that is the core's job, and
/// the whole point of this client is that it does not have any.
///
/// Concurrency: the core's callbacks arrive on its own thread, and every mutation of this
/// object happens inside `DispatchQueue.main.async` (see `Listener`). The class is
/// therefore `@unchecked Sendable` in the boring Swift 5 sense: the main queue is the
/// invariant, and nothing else writes. The only exception is the CONNECT intent itself,
/// which is deliberately issued on `coreQueue` because it can block for the whole
/// reconnect budget (QUALITY_AUDIT §6) — it touches only the captured `Core`, never state.
final class CoreBridge: ObservableObject, @unchecked Sendable {
    // Connection
    @Published var status = "disconnected"
    @Published var online = false
    @Published var connected = false
    @Published var isConnecting = false

    // Sessions. This is the CORE's unified list (main + roam), never a prefix parse of
    // one wire's list (QUALITY_AUDIT §3: `all_sessions` replaces client-side grouping).
    @Published var sessions: [SessionSummary] = []
    @Published var projects: [ProjectSummary] = []
    /// The sidebar's project groups, from the unstable `sources/list` (the stable
    /// onProjects is effectively never emitted).
    @Published var projectInfos: [ProjectInfo] = []
    /// Chats the core flagged as touched (empty-title onSessionTouched) since the last list.
    @Published private var unreadIds: Set<String> = []
    /// A "new chat in project" waits for the core to name the chat, then files it.
    private var pendingProjectFiling: String?
    @Published var currentSessionId: String = ""

    /// Live peer state is observed from the core (status/sessions/new-session). The
    /// host CARDS are saved (RoamPeerStore) so peers re-dial at launch; the device
    /// identity stays the core's own file (Roam.swift).
    @Published var roamPeers: [PeerState] = []
    @Published private(set) var savedPeers: [String: String] = RoamPeerStore.load()

    // The conversation on screen
    let chat = ChatModel()
    /// Provider/model/effort/mode options and the configured-providers inventory.
    let configStore = ConfigStore()
    /// Context ring + breakdown for the chat on screen.
    let contextStore = ContextStore()
    /// The Assistant's board (My Day), from the core's `onTasks`.
    let assistant = AssistantStore()
    /// The detail column shows My Day instead of a chat.
    @Published var showingMyDay = false
    /// A new chat that becomes the Assistant thread once the core names it.
    private var pendingAssistantRename = false
    /// Text from "New…" waiting for its issue chat to open; sent as its first message.
    private var pendingIssuePrompt: String?

    /// An open whose outcome is not known yet. The core paints a cached transcript
    /// BEFORE it asks the server to bind, so a paint is NOT proof of success: the
    /// `onSessionOpened` event is. The snapshot exists only for the opposite case — a
    /// later `on_session_open_failed` must put the previous chat back.
    private struct OpenAttempt {
        let sessionId: String
        let previousSessionId: String
        let snapshot: ChatModel.Snapshot
    }
    private var openAttempt: OpenAttempt?

    // Turn state. `onActiveRun` is authoritative; `core.turnInFlight` is the repair
    // read when an event may have been lost on a reconnect. No timers infer this.
    @Published var prompting = false
    // Published so the sidebar can mark every chat with a turn still running
    // (see `runningElsewhere`).
    @Published private(set) var activeRuns: [String: String] = [:]

    /// True when `sessionId` has a turn running and is not the chat on screen: a turn this
    /// Mac started and then left, or one it picked up from another device when the chat
    /// was opened. `session/list` carries no run state (measured 2026-12-11), so a turn
    /// another device started in a chat this Mac never opened is not known here.
    func runningElsewhere(_ sessionId: String) -> Bool {
        sessionId != currentSessionId && activeRuns[sessionId] != nil
    }
    @Published var replayProgress: (loaded: Int64, total: Int64, done: Bool) = (0, 0, false)
    /// Raised by every "Clear Context…" (menu, donut, popover); ChatView owns the one
    /// confirmation, so the question is asked the same way from everywhere.
    @Published var confirmingClearContext = false
    @Published var contextUsed: Int64 = 0
    @Published var contextSize: Int64 = 0

    /// Server→client file fetches, keyed by the core's request id (with a path fallback
    /// for an older core). `FileEvent.sessionId` keeps a download from another chat from
    /// being credited to the one on screen.
    @Published var fileTransfers: [String: FileTransfer] = [:]

    // Prompts the server is parked on. Both queues are keyed by the SERVER's id, not by
    // "the current prompt": a main-wire approval and a roam peer's form can overlap, and a
    // single slot would strand the first request when the second arrives (CONTRACT §5).
    @Published var permissionPrompts: [PermissionPrompt] = []
    @Published var formPrompts: [ServerFormPrompt] = []
    /// Pinned card fingerprints by peer label, read from the core (never forked here).
    @Published var peerPins: [String: String] = [:]

    var activePermission: PermissionPrompt? { permissionPrompts.first }
    var activeForm: ServerFormPrompt? { formPrompts.first }

    @Published var commands: [SlashCommand] = []

    // Dev advisor (Settings → Dev, global like the other clients)
    @Published var advisorEnabled = UserDefaults.standard.bool(forKey: "advisor") {
        didSet {
            UserDefaults.standard.set(advisorEnabled, forKey: "advisor")
            core?.setAdvisor(on: advisorEnabled)
        }
    }
    @Published var advisorReport: AdvisorReport?

    // Connection settings, persisted so a relaunch does not re-type the key
    @Published var host: String = UserDefaults.standard.string(forKey: "host") ?? ""
    @Published var port: String = UserDefaults.standard.string(forKey: "port") ?? "3284"
    @Published var secretKey: String = UserDefaults.standard.string(forKey: "secret") ?? ""
    @Published var useTls: Bool = UserDefaults.standard.object(forKey: "tls") as? Bool ?? true
    @Published var cwd: String = UserDefaults.standard.string(forKey: "cwd") ?? "/home/colin"
    /// Opt-out for a self-signed tailnet host. Off by default (CONTRACT §8).
    @Published var acceptInvalidCerts: Bool = UserDefaults.standard.bool(forKey: "acceptInvalidCerts")
    /// A private CA's PEM file, read at connect. Empty or unreadable means "no private CA"
    /// (never trust-all).
    @Published var caCertPath: String = UserDefaults.standard.string(forKey: "caCertPath") ?? ""
    @Published var autoConnect: Bool = UserDefaults.standard.bool(forKey: "autoConnect") {
        didSet { UserDefaults.standard.set(autoConnect, forKey: "autoConnect") }
    }

    private var core: Core?
    private var listener: Listener?
    /// The unstable shim is a SECOND uniffi object with its own listener: recipe/elicitation
    /// forms ride it, and its respond intents are the ones that carry a request id.
    private var unstable: GrouseUnstable?
    private var unstableListener: UnstableListener?
    private let coreQueue = DispatchQueue(label: "id.gauvin.grouse.macos.core", qos: .userInitiated)

    /// The PEM at `path`, or nil when unset/empty/unreadable — nil means "system roots
    /// only", never trust-all.
    static func readCaCert(path: String) -> String? {
        let trimmed = path.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty,
              let pem = try? String(contentsOfFile: (trimmed as NSString).expandingTildeInPath, encoding: .utf8),
              !pem.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            if !trimmed.isEmpty { NSLog("grouse.connect: CA file unreadable or empty: %@", trimmed) }
            return nil
        }
        return pem
    }

    /// Where the core keeps transcripts, the session cache and the roam identity.
    static var cacheDir: String {
        let base = FileManager.default.urls(for: .applicationSupportDirectory,
                                            in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory())
        let dir = base.appendingPathComponent("grouse", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.path
    }

    // MARK: - Intents

    func connect() {
        host = host.trimmingCharacters(in: .whitespaces)
        secretKey = secretKey.trimmingCharacters(in: .whitespaces)
        guard !host.isEmpty, !secretKey.isEmpty else {
            status = "host and secret key are required"
            return
        }
        UserDefaults.standard.set(host, forKey: "host")
        UserDefaults.standard.set(port, forKey: "port")
        UserDefaults.standard.set(secretKey, forKey: "secret")
        UserDefaults.standard.set(useTls, forKey: "tls")
        UserDefaults.standard.set(cwd, forKey: "cwd")
        UserDefaults.standard.set(acceptInvalidCerts, forKey: "acceptInvalidCerts")
        UserDefaults.standard.set(caCertPath, forKey: "caCertPath")

        // A second connect means a different server: the old core owns sockets and a
        // runtime thread, so it is disconnected and dropped rather than reused. Queue
        // its close behind any connect still in flight on the background queue.
        let oldCore = core
        core = nil
        listener = nil
        unstable = nil
        unstableListener = nil
        if let oldCore {
            coreQueue.async { oldCore.disconnect() }
        }
        chat.reset()
        sessions = []
        roamPeers = []
        peerPins = [:]
        permissionPrompts = []
        formPrompts = []
        currentSessionId = ""
        openAttempt = nil
        prompting = false
        activeRuns.removeAll()
        fileTransfers.removeAll()

        let listener = Listener(self)
        self.listener = listener
        let core = Core(listener: listener, cacheDir: Self.cacheDir)
        self.core = core
        let unstableListener = UnstableListener(self)
        self.unstableListener = unstableListener
        unstable = GrouseUnstable(listener: unstableListener)
        refreshPins()
        // Roam rides its own iroh links, independent of the main wire: dial saved peers
        // now rather than waiting for the main Ready (a down server must not hide them).
        restoreRoamPeers()
        let advisorOn = advisorEnabled
        let config = ServerConfig(
            host: host,
            port: UInt16(port) ?? 3284,
            secretKey: secretKey,
            useTls: useTls,
            // The public host serves a WebPKI cert. A self-signed tailnet box is a
            // deliberate opt-out, not the default (CONTRACT §8).
            acceptInvalidCerts: acceptInvalidCerts,
            caCertPem: Self.readCaCert(path: caCertPath),
            cwd: cwd,
            autoConnect: false,
            // NOT "grouse-desktop": the server stamps the client on session/new, and
            // claiming another client's name is how the session type gets mislabelled.
            clientId: "grouse-macos",
            initialRecipeId: nil,
            initialProjectId: nil
        )
        isConnecting = true
        status = "connecting"
        // connect* is the one blocking intent in the core (bounded at 15 s per attempt).
        // `connectAttach` binds NOTHING: the old `connect` minted a throwaway session and
        // made it the displayed chat before the user picked one. The main wire is still
        // fully usable — session/list, projects and roam all work with no session bound.
        coreQueue.async { [weak self] in
            core.setAdvisor(on: advisorOn)
            core.connectAttach(config: config)
            DispatchQueue.main.async { [weak self] in
                guard let self, self.core === core else { return }
                self.isConnecting = false
            }
        }
    }

    func disconnect() {
        let oldCore = core
        core = nil
        listener = nil
        unstable = nil
        unstableListener = nil
        if let oldCore {
            coreQueue.async { oldCore.disconnect() }
        }
        online = false
        connected = false
        status = "disconnected"
        isConnecting = false
        openAttempt = nil
        prompting = false
        activeRuns.removeAll()
        // An unanswered prompt must not survive a disconnect: its responder is gone with
        // the old core, and a stale sheet would send an answer to nothing.
        permissionPrompts = []
        formPrompts = []
        peerPins = [:]
    }

    func listSessions() {
        core?.listSessions()
        refreshSessions()
    }

    /// A new chat. `mode` is nil for a normal chat, `"dev"` for a dev session: a mode is a
    /// tag written at `session/new` and cannot be changed afterwards, which is why the
    /// choice is at creation and nowhere else. A `peer` routes the create to that roam
    /// peer with its existing core intent.
    func newChat(mode: String? = nil, peer: String? = nil, projectKey: String? = nil) {
        pendingProjectFiling = projectKey
        showingMyDay = false
        openAttempt = nil
        chat.reset()
        currentSessionId = ""
        prompting = false
        // Runs are per chat: other chats' turns keep running while a new one is drafted,
        // and their sidebar rows keep their marks.
        advisorReport = nil
        if let peer, !peer.isEmpty {
            if let mode, !mode.isEmpty {
                // Blank cwd: the core falls back to the peer connection's own dir.
                core?.roamNewSessionWithMode(label: peer, cwd: "", mode: mode)
            } else {
                core?.roamNewSession(label: peer)
            }
        } else {
            core?.newSessionWithMode(recipeId: nil, projectId: nil, mode: mode)
        }
    }

    func open(sessionId: String) {
        showingMyDay = false
        guard sessionId != currentSessionId else { return }
        unreadIds.remove(sessionId)   // the core clears its own flag when it displays the chat
        // Keep the transcript on screen until the core proves the open landed. A failed
        // `session/load` binds nothing; clearing here used to leave an empty chat with no
        // way back to the conversation the user was reading.
        openAttempt = OpenAttempt(sessionId: sessionId,
                                  previousSessionId: currentSessionId,
                                  snapshot: chat.snapshot())
        currentSessionId = sessionId
        prompting = false          // a turn in another chat is not this chat's turn
        contextStore.clear()       // usage and breakdown belong to the chat on screen

        // The unified list carries roam ids; the CORE says which wire owns each one.
        // `roamOpenSession` also accepts an already-prefixed id and routes it internally,
        // but asking the owner first keeps this client's routing in one place.
        let owner = self.owner(for: sessionId)
        if owner.isRoam, !owner.label.isEmpty {
            core?.roamOpenSession(label: owner.label, sessionId: sessionId)
        } else {
            core?.openSession(sessionId: sessionId)
        }
        // Switch-time repair: a run that started while another chat was on screen was
        // announced through onActiveRun, but asking the core is the authoritative check.
        reconcileTurn(sessionId: sessionId)
    }

    /// Send the composer's text with its attachments. Images go inline as image blocks
    /// (the model sees them); other files go through the core's upload
    /// (`sendPromptWithPaths`): uploaded to the chat's owner, then linked after the text.
    /// A file that cannot be read aborts the send with an alert.
    func send(_ text: String, attachments: [URL] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let (images, paths) = Attachments.split(attachments)
        guard !trimmed.isEmpty || !images.isEmpty || !paths.isEmpty, let core else { return }
        // A turn may have ended without an end notification; the core has already let
        // it go, so do not keep a dead flag that disables the honest Stop state.
        reconcileTurn()
        // The core echoes the prompt into the transcript itself, so the UI does not add a
        // row: doing both is how a chat doubles its own messages.
        let expect = currentSessionId.isEmpty ? nil : SendExpect(sessionId: currentSessionId)
        var blocks: [PromptBlock] = trimmed.isEmpty ? [] : [.text(text: trimmed)]
        blocks += images.map { PromptBlock.image(mimeType: $0.mime, data: $0.base64) }
        let prompt = Prompt(blocks: blocks)
        NSLog("grouse.send: text=%d images=%d files=%d", trimmed.isEmpty ? 0 : 1, images.count, paths.count)
        if paths.isEmpty {
            core.sendPrompt(prompt: prompt, expect: expect)
        } else {
            core.sendPromptWithPaths(prompt: prompt, paths: paths, expect: expect)
        }
        prompting = true   // optimistic until onActiveRun confirms the run
    }

    func cancel() {
        core?.cancel()
        prompting = false
    }

    /// Reload the chat on screen. `full: false` lets the core decide by freshness — an
    /// unchanged chat fetches nothing, a stale one merges what changed, a dropped turn
    /// replays. `full: true` deletes the cache and replays the whole chat from the server.
    /// The core routes a peer's chat to its peer (CONTRACT `refresh_session`).
    func reloadChat(full: Bool) {
        guard !currentSessionId.isEmpty, let core else { return }
        NSLog("grouse.reload: %@ %@", full ? "full" : "changes", currentSessionId)
        core.refreshSession(sessionId: currentSessionId, mode: full ? .full : .quick)
    }

    /// goose's own commands, sent as a prompt in the chat on screen (as the other clients do).
    func compactContext() { send("/compact") }
    func clearContext() { send("/clear") }

    // MARK: - Drafts (client-side only: one composer text per chat)

    /// Not @Published: a keystroke must not redraw every observer of the bridge.
    private var drafts: [String: String] = [:]

    func draft(for sessionId: String) -> String {
        drafts[sessionId] ?? ""
    }

    func saveDraft(_ text: String, for sessionId: String) {
        drafts[sessionId] = text.isEmpty ? nil : text
    }

    func clearDraft(for sessionId: String) {
        drafts[sessionId] = nil
    }

    /// Ask the core for an older page. Outcomes arrive as Upserts + a Window on
    /// `on_item`; there is no client-side history store to duplicate here.
    func loadOlder(count: Int = 40) {
        guard !currentSessionId.isEmpty, let core, chat.beginLoadOlder() else { return }
        core.loadOlder(count: UInt32(count))
    }

    // MARK: - Turn state

    /// A getter, never a timer: used when switching chats, on a fresh Ready (a dropped
    /// wire can lose an end event) and before sending. `onActiveRun` drives the flag in
    /// the ordinary case (QUALITY_AUDIT §3).
    private func reconcileTurn(sessionId sid: String? = nil) {
        let sid = sid ?? currentSessionId
        guard !sid.isEmpty, let core else {
            prompting = false
            return
        }
        prompting = core.turnInFlight(sessionId: sid)
    }

    // MARK: - Sidebar actions

    /// A core exists (connect() was called): peers can be dialed even if the main wire
    /// is down.
    var hasCore: Bool { core != nil }

    func isUnread(_ session: SessionSummary) -> Bool {
        session.id != currentSessionId && (session.hasNew || unreadIds.contains(session.id))
    }

    /// The roam peer that owns a session, or nil for the main wire (asked of the core).
    func peerLabel(for sessionId: String) -> String? {
        let owner = owner(for: sessionId)
        return owner.isRoam && !owner.label.isEmpty ? owner.label : nil
    }

    func archive(sessionId: String) {
        runThenRelist { $0.archiveSession(sessionId: sessionId) }
    }

    func unarchive(sessionId: String) {
        runThenRelist { $0.unarchiveSession(sessionId: sessionId) }
    }

    func rename(sessionId: String, title: String) {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        runThenRelist { $0.renameSession(sessionId: sessionId, title: trimmed) }
    }

    func delete(sessionId: String) {
        if sessionId == currentSessionId {
            chat.reset()
            currentSessionId = ""
        }
        runThenRelist { $0.deleteSession(sessionId: sessionId) }
    }

    /// `session_project` re-lists only project sources, never sessions, so the session
    /// list is asked for again to move the row into its new group.
    func move(sessionId: String, toProject key: String?) {
        guard let unstable else { return }
        NSLog("grouse.sidebar: move session=%@ project=%@", sessionId, key ?? "-")
        coreQueue.async { [weak self] in
            unstable.sessionProject(sessionId: sessionId, projectId: key)
            DispatchQueue.main.async { self?.listSessions() }
        }
    }

    func refreshProjects() {
        guard let unstable else { return }
        coreQueue.async { unstable.sourcesList(sourceType: "project") }
    }

    func handleProjectsJSON(_ json: String) {
        projectInfos = ProjectInfo.parse(json: json)
        NSLog("grouse.sidebar: projects=%d", projectInfos.count)
    }

    private func fileNewChatIfPending(sessionId: String) {
        guard let key = pendingProjectFiling else { return }
        pendingProjectFiling = nil
        move(sessionId: sessionId, toProject: key)
    }

    /// Session intents can block inside the core: run them off the main thread, then
    /// re-list so the sidebar reflects the server.
    private func runThenRelist(_ body: @escaping (Core) -> Void) {
        guard let core else { return }
        coreQueue.async { [weak self] in
            body(core)
            DispatchQueue.main.async { self?.listSessions() }
        }
    }

    // MARK: - Ownership and unified sessions

    private struct ChatOwner {
        let isRoam: Bool
        let label: String
    }

    /// `session_owner(id)` is the core's answer; the id-prefix fallback is only for the
    /// moment before a core exists (nothing can be routed then anyway).
    private func owner(for sessionId: String) -> ChatOwner {
        guard let core else {
            return ChatOwner(isRoam: sessionId.hasPrefix("roam:"),
                             label: Self.peerLabel(from: sessionId))
        }
        let owner = core.sessionOwner(sessionId: sessionId)
        let isRoam = owner.kind == "roam" || owner.kind == "peer"
        let label = owner.label.isEmpty ? Self.peerLabel(from: sessionId) : owner.label
        return ChatOwner(isRoam: isRoam, label: label)
    }

    private static func peerLabel(from sessionId: String) -> String {
        guard sessionId.hasPrefix("roam:") else { return "" }
        let rest = String(sessionId.dropFirst("roam:".count))
        // The FIRST colon separates the label from the wire id: the core rejects
        // ':' in roam labels and resolves the LONGEST known label prefix, so a
        // wire id may itself contain ':' (CONTRACT §3.3/§6).
        if let colon = rest.firstIndex(of: ":") {
            return String(rest[..<colon])
        }
        return rest
    }

    /// The sidebar is the core's unified list, so a peer's chats sit next to the main
    /// wire's. Peers with no sessions yet still get a drawer row from their status event.
    private func refreshSessions() {
        if let core {
            sessions = core.allSessions()
        }
        syncPeersFromSessions()
        refreshPins()
    }

    private func syncPeersFromSessions() {
        for session in sessions {
            let label = Self.peerLabel(from: session.id)
            guard !label.isEmpty else { continue }
            upsertPeer(label, status: nil)
        }
        for idx in roamPeers.indices {
            let prefix = "roam:\(roamPeers[idx].label):"
            roamPeers[idx].sessionCount = sessions.filter { $0.id.hasPrefix(prefix) }.count
        }
    }

    private func upsertPeer(_ label: String, status newStatus: String?) {
        guard !label.isEmpty else { return }
        if let idx = roamPeers.firstIndex(where: { $0.label == label }) {
            if let newStatus { roamPeers[idx].status = newStatus }
        } else {
            roamPeers.append(PeerState(label: label,
                                       status: newStatus ?? "unknown",
                                       sessionCount: 0))
        }
    }

    // MARK: - Roam intents

    /// Validate, save and dial a peer. Returns nil on success, else why nothing happened
    /// (the sheet shows it and stays open).
    @discardableResult
    func connectPeer(label: String, card: String) -> String? {
        let label = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let card = card.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !label.isEmpty, !card.isEmpty else {
            return "A peer label and a connection card are required."
        }
        guard Self.validPeerLabel(label) else {
            return "A peer label cannot be blank, padded, or contain ':'."
        }
        if let reason = RoamCard.problem(card) {
            return "That is not a roam card: \(reason)"
        }
        guard core != nil else {
            return "Connect to the server first — the core that dials peers starts with it."
        }
        savedPeers[label] = card
        RoamPeerStore.save(savedPeers)
        dialPeer(label: label, card: card)
        return nil
    }

    /// Dial a saved peer again (after an error or an explicit disconnect).
    func redialPeer(label: String) {
        guard let card = savedPeers[label] else { return }
        dialPeer(label: label, card: card)
    }

    /// Disconnect and forget the saved card. The core's identity is untouched.
    func forgetPeer(label: String) {
        disconnectPeer(label: label)
        savedPeers.removeValue(forKey: label)
        RoamPeerStore.save(savedPeers)
        roamPeers.removeAll { $0.label == label }
        sessions.removeAll { $0.id.hasPrefix("roam:\(label):") }
        NSLog("grouse.roam: forgot peer %@", label)
    }

    private func restoreRoamPeers() {
        for label in savedPeers.keys.sorted() {
            if let card = savedPeers[label] { dialPeer(label: label, card: card) }
        }
    }

    private func dialPeer(label: String, card: String) {
        guard let core else { return }
        // The pairing screen and the dial must present ONE key: make sure the core's
        // identity file exists before it is read (Roam.swift).
        _ = RoamIdentity.ensureSecret()
        NSLog("grouse.roam: dial peer=%@", label)
        upsertPeer(label, status: "connecting: dialing")
        core.roamConnect(card: card, label: label)
        refreshSessions()
    }

    /// The core rejects the same labels; checking here keeps the sheet honest instead of
    /// watching a dial fail with an Alert. Labels cannot contain ':' because display ids
    /// are `roam:<label>:<id>` and ownership is resolved by label prefix.
    static func validPeerLabel(_ label: String) -> Bool {
        !label.isEmpty
            && label == label.trimmingCharacters(in: .whitespacesAndNewlines)
            && !label.contains(":")
            && !label.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
    }

    func disconnectPeer(label: String) {
        core?.roamDisconnect(label: label)
        upsertPeer(label, status: "disconnected")
        if owner(for: currentSessionId).label == label {
            currentSessionId = ""
            openAttempt = nil
            chat.reset()
            prompting = false
        }
        refreshSessions()
    }

    // MARK: - Roam card pins

    /// The core owns the pin store; this is a read-through cache for the peer row. A
    /// relaunch shows the pins again because `connect()` reads them from the core.
    ///
    /// NOT YET WIRED: `roam_card_pins` / `roam_card_pin_clear` are exported only through
    /// the desktop C ABI (capi.rs), not `#[uniffi::export]`, so the Swift bindings lack
    /// them. Until the core exports them, the peer row shows no pin and Clear is a no-op.
    func refreshPins() {
        peerPins = [:]
    }

    func cardPin(for label: String) -> String {
        peerPins[label] ?? ""
    }

    /// Forget a pin after the user confirmed a re-shared card. The NEXT dial re-enrolls
    /// that label; nothing is auto-enrolled by this client, so a stale card cannot be
    /// silently trusted again.
    func clearPeerPin(label: String) {
        status = "card pin clearing for \(label) isn't available in the macOS build yet (core does not export it via uniffi)"
    }

    // MARK: - Files

    /// Pull the bytes for a server-shared file row. The ROW carries the reference
    /// (path/name/mime/sha256); the bytes never enter the transcript. No new core API is
    /// needed: `fetch_file` already takes the session id and all five fields.
    func fetchFile(rowId: String) {
        guard let file = chat.row(id: rowId)?.item.files.first,
              !file.path.isEmpty, !file.sha256.isEmpty,
              let core else { return }
        core.fetchFile(sessionId: currentSessionId,
                       path: file.path,
                       name: file.name,
                       mime: file.mime,
                       sha256: file.sha256)
    }

    /// The chat's artifacts shelf (gh#123): every file and image its transcript carries,
    /// derived by the CORE from the rows (so it needs no state here). Empty for no chat.
    func artifacts() -> [Artifact] {
        guard let core, !currentSessionId.isEmpty else { return [] }
        return core.artifacts(sessionId: currentSessionId)
    }

    /// Fetch one shelf entry that names a server-side shared file. The bytes ride the
    /// same `on_file` events as a transcript file row (`transfer(forPath:)` follows it).
    func fetchArtifact(_ artifact: Artifact) {
        guard let core, !artifact.path.isEmpty, !artifact.sha256.isEmpty else { return }
        core.fetchFile(sessionId: currentSessionId,
                       path: artifact.path,
                       name: artifact.name,
                       mime: artifact.mime,
                       sha256: artifact.sha256)
    }

    /// The download state for a shelf entry (matched by its server path in this chat).
    func transfer(forPath path: String) -> FileTransfer? {
        guard !path.isEmpty else { return nil }
        return fileTransfers.values.first {
            $0.path == path && ($0.sessionId.isEmpty || $0.sessionId == currentSessionId)
        }
    }

    /// The local path is a content-addressed cache file the core already verified.
    /// Opening it is an OS action, not a protocol one — no core API involved.
    func openFile(path: String) {
        guard !path.isEmpty else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    /// Download state for a shared-file reference, keyed by path within the chat on screen.
    func fileTransfer(for file: UploadedFile) -> FileTransfer? {
        guard !file.path.isEmpty else { return nil }
        return fileTransfers.values.first {
            $0.path == file.path && ($0.sessionId.isEmpty || $0.sessionId == currentSessionId)
        }
    }

    var orderedFileTransfers: [FileTransfer] {
        fileTransfers.values.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    /// Answer ONE request by its tool-call id. Removing by id (rather than clearing a
    /// single slot) is what lets a second request arrive without stranding the first.
    func answerPermission(_ optionId: String?, for id: String) {
        guard let index = permissionPrompts.firstIndex(where: { $0.id == id }) else { return }
        let prompt = permissionPrompts.remove(at: index)
        core?.respondPermission(toolCallId: prompt.request.toolCallId,
                                outcome: optionId.map { .selected(optionId: $0) } ?? .cancelled)
    }

    /// Escape/dismiss means deny every still-open prompt; leaving a responder parked is
    /// worse than a denial, which the server can always ask again.
    func denyAllPermissions() {
        let prompts = permissionPrompts
        permissionPrompts = []
        for prompt in prompts {
            core?.respondPermission(toolCallId: prompt.request.toolCallId, outcome: .cancelled)
        }
    }

    // MARK: - Recipe / elicitation forms

    /// Both forms arrive with (owner, requestId, payload). The payload is the server's raw
    /// JSON; `ServerFormPrompt` only decodes what it can render, but the request id is kept
    /// regardless so even a malformed form can be cancelled instead of parked forever.
    func handleRecipeParams(owner: String, requestId: String, parameters: String) {
        guard !requestId.isEmpty else { return }
        guard !formPrompts.contains(where: { $0.id == requestId }) else { return }
        guard let prompt = ServerFormPrompt.recipe(owner: owner, requestId: requestId,
                                                   payload: parameters) else {
            try? unstable?.respondRecipeParams(requestId: requestId, action: "cancel", values: "{}")
            return
        }
        formPrompts.append(prompt)
    }

    func handleElicitation(owner: String, requestId: String, schema: String) {
        guard !requestId.isEmpty else { return }
        guard !formPrompts.contains(where: { $0.id == requestId }) else { return }
        guard let prompt = ServerFormPrompt.elicitation(owner: owner, requestId: requestId,
                                                        payload: schema) else {
            // decline/cancel carry NO content on the ACP wire, only the action.
            try? unstable?.respondElicitation(requestId: requestId, action: "cancel", content: "")
            return
        }
        formPrompts.append(prompt)
    }

    /// `action` is the server's verb: submit/cancel for recipe params, accept/decline/cancel
    /// for elicitation. It rides WITH the request id — never in place of it.
    func answerForm(_ requestId: String, action: String, values: [String: String]) {
        guard let index = formPrompts.firstIndex(where: { $0.id == requestId }) else { return }
        let prompt = formPrompts.remove(at: index)
        let json = prompt.answerJSON(action: action, textValues: values)
        switch prompt.kind {
        case .recipe:
            let valuesJSON = action == "cancel" ? "{}" : json
            try? unstable?.respondRecipeParams(requestId: requestId, action: action, values: valuesJSON)
        case .elicitation:
            let content = (action == "cancel" || action == "decline") ? "" : json
            try? unstable?.respondElicitation(requestId: requestId, action: action, content: content)
        }
    }

    func cancelAllForms() {
        let prompts = formPrompts
        formPrompts = []
        for prompt in prompts {
            switch prompt.kind {
            case .recipe:
                try? unstable?.respondRecipeParams(requestId: prompt.requestId,
                                                   action: "cancel", values: "{}")
            case .elicitation:
                try? unstable?.respondElicitation(requestId: prompt.requestId,
                                                  action: "cancel", content: "")
            }
        }
    }

    func setConfig(id: String, value: String) {
        core?.setConfigOption(configId: id, value: value)
    }

    func dismissAdvisorReport() {
        advisorReport = nil
    }

    /// Dev-session check for the UI: the mode is the core's derived value on the row.
    var currentIsDev: Bool {
        sessions.first { $0.id == currentSessionId }?.mode == "dev"
    }

    // MARK: - Listener hand-off (main queue)

    func handleAlert(_ message: String) {
        // CONTRACT §3.3: Alert is an advisory failure on a control path with the wire
        // still up. Text only — no change to online, connected or the turn (the desktop
        // does the same at manager.cpp's `s.contains("Alert")` branch).
        status = message
    }

    func handleStatus(_ text: String) {
        status = text
        let wasOnline = online
        online = text == "ready" || text == "syncing"
        connected = online || text == "connecting"
        if text == "ready" || text == "syncing" {
            // A reconnect can close a turn without an end notification; ask the core,
            // which is the only one that knows whether the wire still carries it.
            reconcileTurn()
            refreshSessions()
        } else if text == "disconnected" || text.hasPrefix("error:"),
                  !owner(for: currentSessionId).isRoam {
            // A MAIN wire loss does not end a roam chat's turn.
            prompting = false
        }
        if online && !wasOnline {
            // Every fresh Ready re-lists: the sidebar is the server's view of the world,
            // and this client keeps no copy of it.
            listSessions()
            // The picker's provider filter needs goose's inventory; options themselves
            // arrive on onConfig, and the snapshot covers an event that raced the attach.
            // Unstable intents can block inside the core: never on the main thread
            // (calling providersList here froze the app before the first chat opened).
            if let unstable { coreQueue.async { unstable.providersList() } }
            refreshProjects()
            if let core { configStore.apply(core.config()) }
            openLaunchSessionIfRequested()
        }
    }

    /// Debug hook: `GROUSE_OPEN_SESSION=<id>` opens that chat on the first Ready, so a
    /// chat-open problem can be reproduced (and sampled) without clicking. Fires once.
    private var launchSessionOpened = false
    private func openLaunchSessionIfRequested() {
        guard !launchSessionOpened,
              let id = ProcessInfo.processInfo.environment["GROUSE_OPEN_SESSION"],
              !id.isEmpty else { return }
        launchSessionOpened = true
        NSLog("grouse: GROUSE_OPEN_SESSION opening %@", id)
        open(sessionId: id)
    }

    func handleSessions(_ list: [SessionSummary]) {
        // The event carries the MAIN list; the sidebar shows both wires, so ask the
        // core for the union rather than replacing roam rows with an empty main list.
        sessions = core?.allSessions() ?? list
        syncPeersFromSessions()
    }

    func handleItem(_ op: TranscriptOp) {
        switch op {
        case .reset(let sessionId):
            if openAttempt != nil {
                // The core paints the displayed chat; an unrelated paint while an open
                // is pending must not overwrite the conversation being kept for rollback.
                // The reset's ARRIVAL is not success — onSessionOpened is.
                guard sessionId == currentSessionId else { return }
            } else if currentSessionId.isEmpty && !sessionId.isEmpty {
                // session/new (and a peer create) has no other first name for the chat:
                // the paint's session id is the first thing that names it.
                currentSessionId = sessionId
                reconcileTurn(sessionId: sessionId)
                fileNewChatIfPending(sessionId: sessionId)
            }
        default:
            break
        }
        chat.apply(op)
    }

    func handleUsage(used: Int64, size: Int64, cost: Double) {
        contextUsed = used
        contextSize = size
        contextStore.applyUsage(used: used, size: size)
    }

    /// The breakdown is an estimate the server builds on request (unstable channel).
    func requestContextReport() {
        guard !currentSessionId.isEmpty, let unstable else { return }
        contextStore.markRequested()
        let sessionId = currentSessionId
        coreQueue.async { unstable.contextReport(sessionId: sessionId) }
    }

    func handleContextReport(sessionId: String, json: String) {
        // A breakdown belongs to the chat on screen; a late answer for another is dropped.
        guard sessionId == currentSessionId else { return }
        contextStore.applyReport(json: json)
    }

    func handleProviders(json: String) {
        configStore.applyProviders(json: json)
    }

    func handleRunEnded(sessionId: String, stopReason: String) {
        guard sessionId == currentSessionId else {
            // A background chat's turn is over: drop its sidebar mark even if the
            // empty-run event was lost.
            activeRuns.removeValue(forKey: sessionId)
            reconcileTurn()
            return
        }
        prompting = false
        activeRuns.removeValue(forKey: sessionId)
        // The row's text is final, so the view can stop treating it as a stream and render
        // it (plain-while-streaming, rich-at-finalize).
        chat.endTurn()
    }

    func handleActiveRun(sessionId: String, runId: String) {
        if runId.isEmpty {
            activeRuns.removeValue(forKey: sessionId)
        } else {
            activeRuns[sessionId] = runId
        }
        guard sessionId == currentSessionId else { return }
        if runId.isEmpty {
            // An empty run id is the core's earliest authoritative "over", often before
            // on_run_ended. Do not re-arm Stop from a stale getter here.
            prompting = false
            chat.endTurn()
        } else {
            // A run id means the core has a live turn; the getter is the tie-breaker if
            // an end event crossed this start on the core thread.
            prompting = core?.turnInFlight(sessionId: sessionId)
                ?? !(activeRuns[sessionId] ?? "").isEmpty
        }
    }

    func handlePermission(_ request: PermissionRequest) {
        let prompt = PermissionPrompt(request: request)
        // The core rejects duplicate tool-call ids across wires; a repeat event is the
        // same request, not a second sheet. Keep the first wrapper (its options are the
        // ones the user was shown) and ignore the duplicate.
        guard !permissionPrompts.contains(where: { $0.id == prompt.id }) else { return }
        permissionPrompts.append(prompt)
    }

    /// The prompt shows WHICH chat/wire asked. The core now stamps both fields on the
    /// request; reading them by label keeps this working whether `owner` is generated as a
    /// plain string or as the `SessionOwner` record (both shapes exist across bindings).
    static func requestField(_ name: String, in request: PermissionRequest) -> String {
        let children = Mirror(reflecting: request).children
        guard let child = children.first(where: { $0.label == name }) else { return "" }
        if let text = child.value as? String { return text }
        let nestedChildren = Mirror(reflecting: child.value).children
        func childText(_ key: String) -> String {
            nestedChildren.first(where: { $0.label == key })?.value as? String ?? ""
        }
        let label = childText("label")
        if !label.isEmpty { return label }
        let kind = childText("kind")
        return kind.isEmpty ? String(describing: child.value) : kind
    }

    func permissionSessionTitle(_ request: PermissionRequest) -> String {
        let id = Self.requestField("sessionId", in: request)
        if let title = sessions.first(where: { $0.id == id })?.title, !title.isEmpty {
            return title
        }
        return id.isEmpty ? "this chat" : id
    }

    func permissionOwner(_ request: PermissionRequest) -> String {
        let owner = Self.requestField("owner", in: request)
        return owner.isEmpty ? "main" : owner
    }

    func handleSessionTouched(sessionId: String, title: String) {
        // An empty title is the core's "new activity" signal (hub mark_new): paint the dot
        // now rather than waiting for the next list. Never on the chat on screen.
        if title.isEmpty, sessionId != currentSessionId {
            unreadIds.insert(sessionId)
        }
        if sessions.contains(where: { $0.id == sessionId }) {
            // Only the title arrives here; the row keeps everything else.
            refreshSessions()
        }
    }

    func handleOpened(sessionId: String) {
        guard let attempt = openAttempt,
              attempt.sessionId == currentSessionId,
              sessionId == attempt.sessionId else {
            // A new session's first bind (no open attempt because the user just created
            // it) still needs a chat id, but no snapshot to discard.
            if currentSessionId.isEmpty && !sessionId.isEmpty {
                currentSessionId = sessionId
                reconcileTurn(sessionId: sessionId)
                if pendingAssistantRename {
                    pendingAssistantRename = false
                    rename(sessionId: sessionId, title: assistantTitle)
                }
            }
            return
        }
        openAttempt = nil
        advisorReport = nil
        // Do NOT reset the chat here. A Reset with identical cached rows emits no paint
        // change, and blanking on it is exactly the 2026-11-22 "open empties the chat" bug.
        reconcileTurn(sessionId: sessionId)
    }

    func handleOpenFailed(sessionId: String, message: String) {
        status = "couldn't open that chat: \(message)"
        guard let attempt = openAttempt else { return }
        openAttempt = nil
        // The core binds NOTHING on a failed load. Restore the chat the user was in
        // rather than leaving the id on a session with no transcript (or no session
        // at all). A failure for a chat that is no longer current is just a status line.
        guard sessionId == currentSessionId else { return }
        currentSessionId = attempt.previousSessionId
        chat.restore(attempt.snapshot)
        reconcileTurn(sessionId: attempt.previousSessionId)
    }

    func handleReplay(sessionId: String, loaded: Int64, total: Int64, done: Bool) {
        replayProgress = (loaded, total, done)
        // Replay completion is NOT open success: a cached paint can finish before the
        // `session/load` that can still be refused. onSessionOpened decides.
    }

    func handleFile(_ event: FileEvent) {
        let info = decodeFileEvent(event)
        let key = info.requestId.isEmpty ? "\(info.sessionId):\(info.path)" : info.requestId
        var transfer = fileTransfers[key] ?? FileTransfer(id: key,
                                                          sessionId: info.sessionId,
                                                          path: info.path,
                                                          name: info.name)
        if !info.sessionId.isEmpty { transfer.sessionId = info.sessionId }
        if !info.path.isEmpty { transfer.path = info.path }
        if !info.name.isEmpty { transfer.name = info.name }
        switch info.kind {
        case .progress:
            transfer.state = "downloading"
            transfer.received = info.received
            transfer.total = info.total
        case .saved:
            transfer.state = "saved"
            transfer.localPath = info.localPath
            transfer.received = info.bytes
            transfer.total = info.bytes
            transfer.message = ""
        case .failed:
            transfer.state = "failed"
            transfer.message = info.message
        case .unknown:
            return
        }
        fileTransfers[key] = transfer
    }

    func handleRoamStatus(label: String, status: String) {
        NSLog("grouse.roam: status peer=%@ %@", label, status)
        upsertPeer(label, status: status)
        // The first successful dial of a label enrolls its card in the core; show the
        // fingerprint as soon as the peer reports ready.
        refreshPins()
    }

    func handleRoamSessions(label: String, sessions: [SessionSummary]) {
        NSLog("grouse.roam: sessions peer=%@ count=%d", label, sessions.count)
        upsertPeer(label, status: nil)
        if let core {
            self.sessions = core.allSessions()
        } else {
            // No core to ask: keep the other rows and swap only this peer's.
            let main = self.sessions.filter { !$0.id.hasPrefix("roam:") }
            let others = self.sessions.filter {
                $0.id.hasPrefix("roam:") && !$0.id.hasPrefix("roam:\(label):")
            }
            self.sessions = main + others + sessions
        }
        syncPeersFromSessions()
    }

    func handlePeerNewSession(label: String, sessionId: String) {
        upsertPeer(label, status: nil)
        refreshSessions()
        // The peer unions its just-created (still empty) session into the very next
        // list it emits; until that round-trip lands, name the row here so it is visible
        // and tappable rather than silently lost.
        let prefixed = "roam:\(label):\(sessionId)"
        if !sessions.contains(where: { $0.id == prefixed }) {
            sessions.insert(SessionSummary(id: prefixed,
                                           title: "New chat",
                                           updatedAt: "",
                                           lastMessageSnippet: nil,
                                           projectId: nil,
                                           messageCount: 0,
                                           model: "",
                                           hasRecipe: false,
                                           hasNew: true,
                                           mode: "unknown",
                                           archived: false,
                                           cached: false), at: 0)
        }
        syncPeersFromSessions()
    }

    func handleConfig(_ options: [ConfigOption]) {
        configStore.apply(options)
    }

    func handleCommands(_ list: [SlashCommand]) {
        commands = list
    }

    func handleProjects(_ list: [ProjectSummary]) {
        projects = list
    }

    func handleAdvisorReport(sessionId: String, text: String) {
        guard sessionId == currentSessionId, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return }
        advisorReport = AdvisorReport(sessionId: sessionId, text: text)
    }
}

/// A peer observed through the core's roam callbacks. The connection card is never
/// copied here — it is a capability, and the core owns it.
struct PeerState: Identifiable {
    var id: String { label }
    let label: String
    var status: String
    var sessionCount: Int
}

/// The UI's view of one download. Keyed by the core's request id, so two chats fetching
/// the same server path cannot overwrite each other's progress.
struct FileTransfer: Identifiable {
    let id: String
    var sessionId: String
    var path: String
    var name: String
    var received: UInt64 = 0
    var total: UInt64 = 0
    var state: String = "downloading"
    var message: String = ""
    var localPath: String = ""
}

// MARK: - FileEvent decoding

private enum FileEventKind {
    case progress, saved, failed, unknown
}

private struct FileEventInfo {
    let kind: FileEventKind
    let sessionId: String
    let requestId: String
    let path: String
    let name: String
    let received: UInt64
    let total: UInt64
    let mime: String
    let bytes: UInt64
    let localPath: String
    let message: String
}

/// Read the generated enum's associated values BY LABEL.
///
/// The core is adding `sessionId`/`requestId` to all three `FileEvent` variants; a
/// positional Swift pattern (`case .saved(let path, …)`) would silently bind the wrong
/// fields when those are inserted. Matching the case without its payload and reflecting
/// the labels keeps this client correct across both shapes. The positional indexes are
/// only a fallback for a generator that drops labels.
private func decodeFileEvent(_ event: FileEvent) -> FileEventInfo {
    let kind: FileEventKind
    switch event {
    case .progress: kind = .progress
    case .saved: kind = .saved
    case .failed: kind = .failed
    @unknown default: kind = .unknown
    }

    var labelled: [String: String] = [:]
    var strings: [String] = []
    var numbers: [UInt64] = []
    let mirror = Mirror(reflecting: event)
    for child in mirror.children {
        if let label = child.label, let text = child.value as? String {
            labelled[label] = text
        }
        if let text = child.value as? String { strings.append(text) }
        if let number = child.value as? UInt64 { numbers.append(number) }
    }
    func text(_ label: String, _ index: Int) -> String {
        labelled[label] ?? (strings.indices.contains(index) ? strings[index] : "")
    }
    func number(_ label: String, _ index: Int) -> UInt64 {
        if let raw = labelled[label], let value = UInt64(raw) { return value }
        return numbers.indices.contains(index) ? numbers[index] : 0
    }
    // The two ownership fields are appended to every variant. If an enum generator
    // erases labels, they are the LAST two strings, after the variant's own text fields.
    let baseStrings: Int
    switch kind {
    case .progress: baseStrings = 2              // path, name
    case .saved: baseStrings = 4                 // path, name, mime, localPath
    case .failed: baseStrings = 3                // path, name, message
    case .unknown: baseStrings = 0
    }
    let hasOwnerFields = strings.count >= baseStrings + 2
    func sessionId() -> String {
        labelled["sessionId"] ?? (hasOwnerFields ? strings[strings.count - 2] : "")
    }
    func requestId() -> String {
        labelled["requestId"] ?? (hasOwnerFields ? strings[strings.count - 1] : "")
    }

    return FileEventInfo(
        kind: kind,
        sessionId: sessionId(),
        requestId: requestId(),
        path: text("path", 0),
        name: text("name", 1),
        received: number("received", 0),
        total: number("total", 1),
        mime: text("mime", 2),
        bytes: number("bytes", 0),
        localPath: text("localPath", 3),
        message: text("message", 2)
    )
}

/// A permission request as sheet state. Identity is the core's tool-call id, which is also
/// the key of the responder on the owning wire: answering by this id cannot hit another
/// chat's prompt, and a second request cannot replace an unanswered one.
struct PermissionPrompt: Identifiable {
    var id: String { request.toolCallId }
    let request: PermissionRequest
}

/// The advisor's review of the turn that just ended. Not part of the transcript: it is
/// about the turn, and replaying it as history would have the advisor reviewing itself.
// MARK: - Assistant (My Day, the board, issue chats)

extension CoreBridge {
    /// The Assistant chat: the newest chat titled "Assistant", the main wire's first.
    var assistantSessionId: String? {
        let named = sessions.filter { $0.title == assistantTitle }
        let main = named.filter { !owner(for: $0.id).isRoam }
        return (main.isEmpty ? named : main).max { $0.updatedAt < $1.updatedAt }?.id
    }

    var onAssistant: Bool {
        !currentSessionId.isEmpty && currentSessionId == assistantSessionId
    }

    /// Open the Assistant chat, or start one (renamed "Assistant" once the core names it).
    func openAssistant() {
        if let id = assistantSessionId {
            open(sessionId: id)
        } else {
            newChat()
            pendingAssistantRename = true
        }
    }

    func showMyDay() {
        showingMyDay = true
        refreshTasks()
    }

    func refreshTasks() {
        guard let core else { return }
        assistant.loading = true
        coreQueue.async { core.tasksRefresh() }
    }

    func handleTasks(_ json: String) {
        let lists = MyDayLists.parse(json: json)
        assistant.lists = lists
        assistant.loading = false
        assistant.loaded = true
        if !lists.error.isEmpty { status = lists.error }
        NSLog("grouse.myday: open=%d handed=%d cached=%d", lists.open.count, lists.handed.count,
              lists.cached ? 1 : 0)
    }

    /// One tap on Done / Not real: `state` is `done` or `dropped`; the core sends it as
    /// the user's own verdict, which the assistant learns from.
    func closeTask(id: String, state: String, resolution: String) {
        guard let core else { return }
        coreQueue.async { core.taskClose(id: id, state: state, resolution: resolution) }
    }

    func snoozeTask(id: String) {
        guard let core else { return }
        let until = nextMorning()
        coreQueue.async { core.taskSnooze(id: id, until: until, reason: "snoozed on the Mac") }
    }

    func answerDecision(id: String, option: String) {
        guard let core else { return }
        coreQueue.async { core.decisionAnswer(id: id, option: option) }
    }

    func decidePrepared(id: String, hash: String, verdict: String) {
        guard let core else { return }
        coreQueue.async { core.preparedDecide(id: id, content: hash, verdict: verdict) }
    }

    /// Send a drafted reply. Who it goes to was confirmed in the send sheet; the core
    /// binds the send to exactly these recipients.
    func sendPrepared(id: String, prepared: Prepared) {
        guard let core else { return }
        NSLog("grouse.myday: sending the prepared reply on %@", id)
        coreQueue.async {
            core.preparedSend(id: id, content: prepared.hash, to: prepared.sendTo, cc: prepared.sendCc)
        }
    }

    /// Talk about one item in its own issue chat; the chat opens on `onThreadReady`.
    func discussItem(_ item: TaskItem) {
        guard let core else { return }
        coreQueue.async { core.openIssue(itemId: item.id) }
    }

    /// File something new in its own issue chat, `text` as its first message.
    func newIssue(_ text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, let core else { return }
        pendingIssuePrompt = t
        coreQueue.async { core.newIssue(text: t) }
    }

    func handleThreadReady(label: String, sessionId: String) {
        NSLog("grouse.myday: thread ready label=%@", label)
        open(sessionId: sessionId)
        if let prompt = pendingIssuePrompt {
            pendingIssuePrompt = nil
            send(prompt)
        }
        listSessions()
    }
}

struct AdvisorReport: Identifiable {
    let id = UUID()
    let sessionId: String
    let text: String
}
