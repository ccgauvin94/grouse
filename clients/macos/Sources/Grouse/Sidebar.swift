import GrouseCore
import SwiftUI

// The sidebar, matching the desktop's main.qml / sessionlistmodel.cpp:
//
//   Projects (one collapsible group per project, by name) → roam peers → Chats (unfiled).
//   A peer is ALWAYS a group, even with no chats: its header is the endpoint itself
//   (status dot, actions), its rows are that peer's chats. Peers sit above Chats
//   because Chats is long and a peer at the bottom was effectively invisible.
//   Sessions newest first within a group. Archived rows stay in place, greyed.
//
// * Projects come from the unstable `sourcesList("project")` (the stable onProjects is
//   effectively never emitted). A session's projectId arrives as a short name or a full
//   path; both collapse to one key (basename, `.md` stripped). A session filed under an
//   unknown project falls back to Chats once the project list is non-empty.
// * The owner of a session (main vs a roam peer) comes from the CORE (`sessionOwner`),
//   never from parsing the id (AGENTS.md).
// * Search: case-insensitive substring on title or snippet; an active filter expands every
//   group.
// * Unread dot: `SessionSummary.hasNew`, or the core's "touched with an empty title"
//   signal; cleared on open; never on the chat on screen.

struct ProjectInfo: Identifiable, Equatable {
    var id: String { key }
    let key: String
    let name: String
    let path: String

    static func key(from raw: String) -> String {
        var k = raw.split(separator: "/").last.map(String.init) ?? raw
        if k.hasSuffix(".md") { k.removeLast(3) }
        return k
    }

    /// Raw JSON from `sources/list`: [{path, name, description, content, id?}].
    static func parse(json: String) -> [ProjectInfo] {
        guard let data = json.data(using: .utf8),
              let array = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return [] }
        return array.compactMap { entry in
            let path = entry["path"] as? String ?? ""
            let name = entry["name"] as? String ?? ""
            let key = key(from: path.isEmpty ? name : path)
            guard !key.isEmpty else { return nil }
            return ProjectInfo(key: key, name: name.isEmpty ? key : name, path: path)
        }
        .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }
}

struct SidebarGroup: Identifiable {
    enum Kind: Equatable {
        case project(ProjectInfo)
        case chats
        case peer(String)
    }

    let kind: Kind
    var sessions: [SessionSummary]

    var id: String {
        switch kind {
        case .project(let p): return "project:\(p.key)"
        case .chats: return "chats"
        case .peer(let label): return "peer:\(label)"
        }
    }

    var title: String {
        switch kind {
        case .project(let p): return p.name
        case .chats: return "Chats"
        case .peer(let label): return "peer: \(label)"
        }
    }
}

enum SidebarGrouping {
    /// Pure: sessions + projects + owner lookup → ordered groups. `filter` hides
    /// non-matching sessions (and groups left empty by it).
    static func groups(sessions: [SessionSummary],
                       projects: [ProjectInfo],
                       peerLabel: (String) -> String?,
                       peers: [String],
                       filter: String) -> [SidebarGroup] {
        let needle = filter.trimmingCharacters(in: .whitespaces).lowercased()
        let visible = needle.isEmpty ? sessions : sessions.filter {
            $0.title.lowercased().contains(needle)
                || ($0.lastMessageSnippet ?? "").lowercased().contains(needle)
        }
        let projectKeys = Set(projects.map(\.key))
        var byProject: [String: [SessionSummary]] = [:]
        var chats: [SessionSummary] = []
        var byPeer: [String: [SessionSummary]] = [:]

        for session in visible {
            if let label = peerLabel(session.id) {
                byPeer[label, default: []].append(session)
                continue
            }
            let key = ProjectInfo.key(from: session.projectId ?? "")
            if !key.isEmpty, projectKeys.contains(key) {
                byProject[key, default: []].append(session)
            } else {
                chats.append(session)
            }
        }

        func newestFirst(_ list: [SessionSummary]) -> [SessionSummary] {
            list.sorted { $0.updatedAt > $1.updatedAt }
        }

        var out: [SidebarGroup] = []
        for project in projects {
            let list = byProject[project.key] ?? []
            // With no filter an empty project still shows (it is a place to start a chat).
            if !list.isEmpty || needle.isEmpty {
                out.append(SidebarGroup(kind: .project(project), sessions: newestFirst(list)))
            }
        }
        let peerLabels = Set(peers).union(byPeer.keys).sorted()
        for label in peerLabels {
            let list = byPeer[label] ?? []
            if !list.isEmpty || needle.isEmpty {
                out.append(SidebarGroup(kind: .peer(label), sessions: newestFirst(list)))
            }
        }
        if !chats.isEmpty || needle.isEmpty {
            out.append(SidebarGroup(kind: .chats, sessions: newestFirst(chats)))
        }
        return out
    }
}

struct SidebarView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @State private var showPeerSheet = false
    @State private var filter = ""
    @AppStorage("sidebarCollapsed") private var collapsedRaw = ""

    private var collapsed: Set<String> {
        Set(collapsedRaw.split(separator: "\n").map(String.init))
    }

    private func isExpanded(_ id: String) -> Binding<Bool> {
        Binding(
            get: { !filter.isEmpty || !collapsed.contains(id) },
            set: { expanded in
                var set = collapsed
                if expanded { set.remove(id) } else { set.insert(id) }
                collapsedRaw = set.sorted().joined(separator: "\n")
            }
        )
    }

    var body: some View {
        let groups = SidebarGrouping.groups(
            sessions: bridge.sessions,
            projects: bridge.projectInfos,
            peerLabel: { bridge.peerLabel(for: $0) },
            peers: bridge.roamPeers.map(\.label),
            filter: filter
        )
        List(selection: Binding(
            get: { bridge.currentSessionId },
            set: { id in if let id, id != bridge.currentSessionId { bridge.open(sessionId: id) } }
        )) {
            ForEach(groups) { group in
                Section(isExpanded: isExpanded(group.id)) {
                    ForEach(group.sessions) { session in
                        SessionRow(session: session,
                                   unread: bridge.isUnread(session),
                                   isRoam: bridge.peerLabel(for: session.id) != nil)
                            .tag(session.id)
                    }
                } header: {
                    GroupHeader(group: group)
                }
            }
        }
        .listStyle(.sidebar)
        .searchable(text: $filter, placement: .sidebar, prompt: "Search chats")
        .sheet(isPresented: $showPeerSheet) {
            PeerConnectSheet()
        }
        .overlay {
            if bridge.sessions.isEmpty {
                ContentUnavailableView(
                    "No chats yet",
                    systemImage: "bubble.left.and.bubble.right",
                    description: Text("Start one with ⌘N, or ⌘⇧N for a dev chat.")
                )
            } else if !filter.isEmpty && groups.allSatisfy({ $0.sessions.isEmpty }) {
                ContentUnavailableView.search(text: filter)
            }
        }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Button("New Chat") { bridge.newChat() }
                    Button("New Dev Chat") { bridge.newChat(mode: "dev") }
                    Divider()
                    Button("Reload") { bridge.listSessions() }
                    Divider()
                    Button("Add Roam Peer…") { showPeerSheet = true }
                    Button("Disconnect") { bridge.disconnect() }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
        }
    }
}

private struct GroupHeader: View {
    @EnvironmentObject private var bridge: CoreBridge
    let group: SidebarGroup

    var body: some View {
        if case .peer(let label) = group.kind {
            PeerHeader(label: label, chatCount: group.sessions.count)
        } else {
            standardHeader
        }
    }

    private var standardHeader: some View {
        Group {
            if case .project = group.kind {
                // Projects are the sidebar's main structure, so their headers read as
                // titles (headline, primary colour, filled accent folder) rather than the
                // small grey section caption the Chats and peer groups keep.
                HStack(spacing: 6) {
                    Image(systemName: "folder.fill")
                        .foregroundStyle(.tint)
                    Text(group.title)
                        .font(.headline)
                        .foregroundStyle(.primary)
                    Spacer()
                    if !group.sessions.isEmpty {
                        Text("\(group.sessions.count)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.top, 6)
            } else {
                HStack {
                    Text(group.title)
                    Spacer()
                }
            }
        }
        .contextMenu {
            switch group.kind {
            case .project(let project):
                Button("New Chat in \(project.name)") { bridge.newChat(projectKey: project.key) }
                Button("New Dev Chat in \(project.name)") { bridge.newChat(mode: "dev", projectKey: project.key) }
            case .chats:
                Button("New Chat") { bridge.newChat() }
            case .peer:
                EmptyView()   // PeerHeader owns its own menu
            }
        }
    }
}

struct SessionRow: View {
    @EnvironmentObject private var bridge: CoreBridge
    let session: SessionSummary
    let unread: Bool
    let isRoam: Bool
    @State private var renaming = false
    @State private var newTitle = ""
    @State private var confirmDelete = false

    var body: some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    // "</>" marks a dev session — a readout, not a toggle: the mode is a tag
                    // written at creation and the server cannot change one afterwards.
                    if session.mode == "dev" {
                        Image(systemName: "chevron.left.forwardslash.chevron.right")
                            .font(.caption2)
                            .foregroundStyle(.tint)
                            .help("Dev session")
                    }
                    Text(session.title.isEmpty ? "Untitled chat" : session.title)
                        .lineLimit(1)
                        .fontWeight(unread ? .semibold : .regular)
                }
                Text(session.lastMessageSnippet?.isEmpty == false
                     ? session.lastMessageSnippet!
                     : "\(session.messageCount) msgs")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
            if unread {
                Circle().fill(Color.accentColor).frame(width: 7, height: 7).help("New activity")
            }
        }
        .padding(.vertical, 2)
        .opacity(session.archived ? 0.5 : 1)
        .contextMenu {
            Button("Rename…") {
                newTitle = session.title
                renaming = true
            }
            if session.archived {
                Button("Restore from Archive") { bridge.unarchive(sessionId: session.id) }
            } else {
                Button("Archive") { bridge.archive(sessionId: session.id) }
            }
            if !isRoam, !bridge.projectInfos.isEmpty {
                Menu("Move to Project") {
                    ForEach(bridge.projectInfos) { project in
                        Button(project.name) { bridge.move(sessionId: session.id, toProject: project.key) }
                    }
                    Divider()
                    Button("No Project") { bridge.move(sessionId: session.id, toProject: nil) }
                }
            }
            Divider()
            Button("Delete…", role: .destructive) { confirmDelete = true }
        }
        .alert("Rename chat", isPresented: $renaming) {
            TextField("Title", text: $newTitle)
            Button("Rename") { bridge.rename(sessionId: session.id, title: newTitle) }
            Button("Cancel", role: .cancel) {}
        }
        .confirmationDialog("Delete “\(session.title.isEmpty ? "Untitled chat" : session.title)”?",
                            isPresented: $confirmDelete) {
            Button("Delete", role: .destructive) { bridge.delete(sessionId: session.id) }
        } message: {
            Text("This deletes the chat on the server. It cannot be undone.")
        }
    }
}

/// A roam peer's group header: the endpoint itself. Status comes from
/// `on_roam_peer_status`; the chats underneath are the peer's own (`roam:<label>:…`).
struct PeerHeader: View {
    @EnvironmentObject private var bridge: CoreBridge
    let label: String
    let chatCount: Int
    @State private var showPinConfirm = false
    @State private var showForgetConfirm = false

    private var status: String {
        bridge.roamPeers.first { $0.label == label }?.status ?? "not connected"
    }
    private var isReady: Bool { status.hasPrefix("ready") }
    private var pin: String { bridge.cardPin(for: label) }

    private var dotColor: Color {
        if isReady { return .green }
        if status.hasPrefix("error") || status.contains("giving up") { return .red }
        if status.hasPrefix("connecting") { return .orange }
        return .secondary
    }

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .foregroundStyle(.tint)
            Text(label)
                .font(.headline)
                .foregroundStyle(.primary)
            Circle().fill(dotColor).frame(width: 7, height: 7).help(status)
            if !isReady {
                Text(status)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            Spacer()
            if chatCount > 0 {
                Text("\(chatCount)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.top, 6)
        .contextMenu {
            Button("New Chat on \(label)") { bridge.newChat(peer: label) }
                .disabled(!isReady)
            Button("New Dev Chat on \(label)") { bridge.newChat(mode: "dev", peer: label) }
                .disabled(!isReady)
            Divider()
            if bridge.savedPeers[label] != nil {
                Button("Reconnect") { bridge.redialPeer(label: label) }
            }
            Button("Disconnect") { bridge.disconnectPeer(label: label) }
            Divider()
            Button("Clear Card Pin…") { showPinConfirm = true }
                .disabled(pin.isEmpty)
            Button("Forget Peer…", role: .destructive) { showForgetConfirm = true }
        }
        .confirmationDialog("Forget \(label)?", isPresented: $showForgetConfirm) {
            Button("Forget", role: .destructive) { bridge.forgetPeer(label: label) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Disconnects and removes the saved card. Its chats stay on the host; add the card again to reach them.")
        }
        .confirmationDialog("Forget the pinned card for \(label)?", isPresented: $showPinConfirm) {
            Button("Clear Pin", role: .destructive) { bridge.clearPeerPin(label: label) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The next dial re-enrolls the card you paste. Verify the new card with the peer out of band first.")
        }
    }
}

/// Add a roam peer: paste the HOST's card and give it a label. The host must already
/// have accepted THIS device's card (shown here to copy), or the dial is refused.
struct PeerConnectSheet: View {
    @EnvironmentObject private var bridge: CoreBridge
    @Environment(\.dismiss) private var dismiss
    @State private var label = ""
    @State private var card = ""
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Connect to a roam peer").font(.headline)
            DeviceCardBox()
            Divider()
            TextField("Peer label (e.g. home)", text: $label)
            if !label.isEmpty && !CoreBridge.validPeerLabel(label) {
                Text("A label cannot be padded, blank, or contain ':' — roam ids are roam:<label>:<id>.")
                    .font(.caption)
                    .foregroundStyle(.red)
            }
            Text("The host's connection card (goose+roam://…)")
                .font(.caption)
                .foregroundStyle(.secondary)
            TextEditor(text: $card)
                .font(.caption.monospaced())
                .frame(height: 90)
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(.quaternary))
            if let error {
                Text(error).font(.caption).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Connect") {
                    error = bridge.connectPeer(label: label, card: card)
                    if error == nil { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!CoreBridge.validPeerLabel(label)
                          || card.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 460)
    }
}

/// This device's roam card with a copy button: what the host pastes into
/// `roam peers accept` before this device can dial it.
struct DeviceCardBox: View {
    @State private var card: String?
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("This device's card — the host must accept it first (`roam peers accept`):")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack(spacing: 6) {
                Text(card ?? "Unavailable — the identity file could not be read or created.")
                    .font(.caption.monospaced())
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(copied ? "Copied" : "Copy") {
                    guard let card else { return }
                    copyToPasteboard(card)
                    copied = true
                    DispatchQueue.main.asyncAfter(deadline: .now() + 2) { copied = false }
                }
                .disabled(card == nil)
            }
        }
        .onAppear { card = RoamIdentity.deviceCard() }
    }
}
