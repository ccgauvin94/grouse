import GrouseCore
import SwiftUI

// The sidebar: two tabs.
//
//   Chats — a collapsible PROJECTS section (one card per project, each collapsible), then
//           a collapsible CHATS section (unfiled chats).
//   Roam  — one card per roam peer, always shown even with no chats: its header is the
//           endpoint itself (status dot, actions), its rows are that peer's chats.
//   Sessions newest first within a group. Archived rows stay in place, greyed.
//   Collapse state and the tab are remembered (UserDefaults); a search expands everything.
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

/// The sidebar's two tabs. Roam peers are a tab of their own: a peer is a separate
/// connection with its own chats, and mixing them into the main list buried them.
enum SidebarTab: String, CaseIterable, Identifiable {
    case chats, roam
    var id: String { rawValue }
    var title: String { self == .chats ? "Chats" : "Roam" }
}

struct SidebarView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @State private var showPeerSheet = false
    @State private var filter = ""
    @AppStorage("sidebarCollapsed") private var collapsedRaw = ""
    @AppStorage("sidebarTab") private var tabRaw = SidebarTab.chats.rawValue
    @FocusState private var listFocused: Bool

    private var tab: SidebarTab { SidebarTab(rawValue: tabRaw) ?? .chats }

    private var collapsed: Set<String> {
        Set(collapsedRaw.split(separator: "\n").map(String.init))
    }

    /// Collapse state per section/card id, remembered across launches. A search expands
    /// everything, so a match is never hidden inside a closed card.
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
        let projects = groups.filter { if case .project = $0.kind { return true } else { return false } }
        let peers = groups.filter { if case .peer = $0.kind { return true } else { return false } }
        let chats = groups.first { $0.kind == .chats }
        let order = visibleOrder(projects: projects, peers: peers, chats: chats)

        VStack(spacing: 0) {
            Picker("Sidebar", selection: $tabRaw) {
                ForEach(SidebarTab.allCases) { tab in
                    Text(tabLabel(tab, peers: peers)).tag(tab.rawValue)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .controlSize(.large)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 8)

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 6) {
                    switch tab {
                    case .chats:
                        chatsTab(projects: projects, chats: chats)
                    case .roam:
                        roamTab(peers: peers)
                    }
                }
                .padding(.leading, 10)
                // The overlay scroller draws over the last ~12 pt; counts and buttons stay
                // clear of it.
                .padding(.trailing, 16)
                .padding(.bottom, 12)
            }
            .focusable()
            .focusEffectDisabled()
            .focused($listFocused)
            .onKeyPress(.downArrow) { step(1, in: order) }
            .onKeyPress(.upArrow) { step(-1, in: order) }
        }
        .searchable(text: $filter, placement: .sidebar, prompt: "Search chats")
        .sheet(isPresented: $showPeerSheet) {
            PeerConnectSheet()
        }
        .overlay {
            if tab == .chats && bridge.sessions.isEmpty {
                ContentUnavailableView(
                    "No chats yet",
                    systemImage: "bubble.left.and.bubble.right",
                    description: Text("Start one with ⌘N, or ⌘⇧N for a dev chat.")
                )
            } else if !filter.isEmpty && order.isEmpty {
                ContentUnavailableView.search(text: filter)
            }
        }
        // Opening a chat from elsewhere (a menu, a new chat on a peer, a launch) shows the
        // tab it is in and opens the section and card that hold it.
        .onChange(of: bridge.currentSessionId, initial: true) { _, id in
            reveal(id)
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

    // MARK: Tabs

    @ViewBuilder
    private func chatsTab(projects: [SidebarGroup], chats: SidebarGroup?) -> some View {
        if filter.isEmpty {
            AssistantSidebarRows(store: bridge.assistant)
                .padding(.bottom, 6)
        }
        if !projects.isEmpty {
            let open = isExpanded("section:projects")
            SidebarSectionHeader(title: "Projects", count: projects.count, expanded: open)
            if open.wrappedValue {
                ForEach(projects) { group in
                    GroupCard(group: group, expanded: isExpanded(group.id))
                }
            }
        }
        if let chats {
            let open = isExpanded("section:chats")
            SidebarSectionHeader(title: "Chats", count: chats.sessions.count, expanded: open,
                                 addHelp: "New chat") { bridge.newChat() }
                .padding(.top, projects.isEmpty ? 0 : 8)
            if open.wrappedValue {
                ForEach(chats.sessions) { session in
                    sessionRow(session)
                }
            }
        }
    }

    @ViewBuilder
    private func roamTab(peers: [SidebarGroup]) -> some View {
        if peers.isEmpty && filter.isEmpty {
            VStack(spacing: 10) {
                Image(systemName: "point.3.connected.trianglepath.dotted")
                    .font(.system(size: 28))
                    .foregroundStyle(.tertiary)
                Text("No roam peers")
                    .font(.headline)
                Text("Add a peer's connection card to reach the goose running on it.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 28)
        }
        ForEach(peers) { group in
            GroupCard(group: group, expanded: isExpanded(group.id))
        }
        if filter.isEmpty {
            Button {
                showPeerSheet = true
            } label: {
                Label("Add Roam Peer…", systemImage: "plus")
                    .frame(maxWidth: .infinity)
            }
            .controlSize(.large)
            .padding(.top, 6)
        }
    }

    private func sessionRow(_ session: SessionSummary) -> some View {
        SessionRow(session: session,
                   unread: bridge.isUnread(session),
                   isRoam: bridge.peerLabel(for: session.id) != nil,
                   selected: session.id == bridge.currentSessionId)
    }

    private func tabLabel(_ tab: SidebarTab, peers: [SidebarGroup]) -> String {
        guard tab == .roam else { return tab.title }
        // A peer chat with news is otherwise invisible from the Chats tab.
        let unread = peers.contains { $0.sessions.contains(where: bridge.isUnread) }
        return unread ? "Roam •" : "Roam"
    }

    private func reveal(_ id: String) {
        guard !id.isEmpty else { return }
        var open: [String] = []
        if let label = bridge.peerLabel(for: id) {
            if tab != .roam { tabRaw = SidebarTab.roam.rawValue }
            open = ["peer:\(label)"]
        } else {
            if tab != .chats { tabRaw = SidebarTab.chats.rawValue }
            let raw = bridge.sessions.first { $0.id == id }?.projectId ?? ""
            let key = ProjectInfo.key(from: raw)
            if !key.isEmpty, bridge.projectInfos.contains(where: { $0.key == key }) {
                open = ["section:projects", "project:\(key)"]
            } else {
                open = ["section:chats"]
            }
        }
        let set = collapsed.subtracting(open)
        if set != collapsed { collapsedRaw = set.sorted().joined(separator: "\n") }
    }

    // MARK: Keyboard

    /// The session ids in the order they are drawn on the current tab (collapsed cards
    /// and sections excluded): what ↑/↓ walk through.
    private func visibleOrder(projects: [SidebarGroup], peers: [SidebarGroup], chats: SidebarGroup?) -> [String] {
        func open(_ id: String) -> Bool { !filter.isEmpty || !collapsed.contains(id) }
        var ids: [String] = []
        switch tab {
        case .chats:
            if open("section:projects") {
                for group in projects where open(group.id) { ids += group.sessions.map(\.id) }
            }
            if let chats, open("section:chats") { ids += chats.sessions.map(\.id) }
        case .roam:
            for group in peers where open(group.id) { ids += group.sessions.map(\.id) }
        }
        return ids
    }

    private func step(_ delta: Int, in order: [String]) -> KeyPress.Result {
        guard !order.isEmpty else { return .ignored }
        let current = order.firstIndex(of: bridge.currentSessionId)
        let next: Int
        if let current {
            next = min(max(current + delta, 0), order.count - 1)
        } else {
            next = delta > 0 ? 0 : order.count - 1
        }
        if order[next] != bridge.currentSessionId { bridge.open(sessionId: order[next]) }
        return .handled
    }
}

/// The chevron every collapsible thing in the sidebar uses: large enough to hit, and on
/// the LEADING side, where the scroller cannot cover it.
struct SidebarChevron: View {
    let expanded: Bool

    var body: some View {
        Image(systemName: "chevron.right")
            .font(.system(size: 12, weight: .bold))
            .foregroundStyle(.secondary)
            .rotationEffect(.degrees(expanded ? 90 : 0))
            .frame(width: 18, height: 18)
            .animation(.easeOut(duration: 0.15), value: expanded)
    }
}

/// "PROJECTS" / "CHATS": a collapsible section title with a count and an optional +.
private struct SidebarSectionHeader: View {
    let title: String
    let count: Int
    @Binding var expanded: Bool
    var addHelp: String? = nil
    var onAdd: (() -> Void)? = nil

    var body: some View {
        HStack(spacing: 6) {
            SidebarChevron(expanded: expanded)
            Text(title.uppercased())
                .font(.system(size: 11, weight: .bold))
                .tracking(0.6)
                .foregroundStyle(.secondary)
            Text("\(count)")
                .font(.system(size: 11, weight: .medium).monospacedDigit())
                .foregroundStyle(.tertiary)
            Spacer()
            if let onAdd {
                Button(action: onAdd) {
                    Image(systemName: "plus")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help(addHelp ?? "New")
            }
        }
        .padding(.horizontal, 4)
        .padding(.top, 6)
        .padding(.bottom, 2)
        .contentShape(Rectangle())
        .onTapGesture { withAnimation(.easeOut(duration: 0.18)) { expanded.toggle() } }
    }
}

/// A project or a roam peer: a card whose header collapses its chats.
private struct GroupCard: View {
    @EnvironmentObject private var bridge: CoreBridge
    let group: SidebarGroup
    @Binding var expanded: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                SidebarChevron(expanded: expanded)
                header
                addButton
            }
            .padding(.vertical, 4)
            .padding(.trailing, 2)
            .contentShape(Rectangle())
            .onTapGesture { withAnimation(.easeOut(duration: 0.18)) { expanded.toggle() } }

            if expanded {
                if group.sessions.isEmpty {
                    Text("No chats yet")
                        .font(.callout)
                        .foregroundStyle(.tertiary)
                        .padding(.leading, 26)
                        .padding(.vertical, 4)
                }
                ForEach(group.sessions) { session in
                    SessionRow(session: session,
                               unread: bridge.isUnread(session),
                               isRoam: bridge.peerLabel(for: session.id) != nil,
                               selected: session.id == bridge.currentSessionId)
                }
            }
        }
        .padding(6)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator.opacity(0.5)))
    }

    @ViewBuilder
    private var header: some View {
        switch group.kind {
        case .project(let project):
            HStack(spacing: 7) {
                Image(systemName: "folder.fill")
                    .foregroundStyle(.tint)
                Text(project.name)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(1)
                Spacer(minLength: 4)
                if !group.sessions.isEmpty {
                    Text("\(group.sessions.count)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
            .contextMenu {
                Button("New Chat in \(project.name)") { bridge.newChat(projectKey: project.key) }
                Button("New Dev Chat in \(project.name)") { bridge.newChat(mode: "dev", projectKey: project.key) }
            }
        case .peer(let label):
            PeerHeader(label: label, chatCount: group.sessions.count)
        case .chats:
            Text(group.title)
        }
    }

    @ViewBuilder
    private var addButton: some View {
        switch group.kind {
        case .project(let project):
            CardAddButton(help: "New chat in \(project.name)") { bridge.newChat(projectKey: project.key) }
        case .peer(let label):
            let ready = bridge.roamPeers.first { $0.label == label }?.status.hasPrefix("ready") ?? false
            CardAddButton(help: "New chat on \(label)") { bridge.newChat(peer: label) }
                .disabled(!ready)
        case .chats:
            EmptyView()
        }
    }
}

private struct CardAddButton: View {
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "plus")
                .font(.system(size: 12, weight: .semibold))
                .frame(width: 22, height: 22)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .help(help)
    }
}

struct SessionRow: View {
    @EnvironmentObject private var bridge: CoreBridge
    let session: SessionSummary
    let unread: Bool
    let isRoam: Bool
    let selected: Bool
    @State private var hovering = false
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
                     : session.messageCount >= 0 ? "\(session.messageCount) msgs" : "")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
            if bridge.runningElsewhere(session.id) {
                ProgressView()
                    .controlSize(.mini)
                    .help("Turn in progress")
                    .accessibilityLabel("Turn in progress")
            }
            if unread {
                Circle().fill(Color.accentColor).frame(width: 7, height: 7).help("New activity")
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(
            RoundedRectangle(cornerRadius: 7)
                .fill(selected ? Color.accentColor.opacity(0.32)
                               : Color.primary.opacity(hovering ? 0.07 : 0))
        )
        .contentShape(RoundedRectangle(cornerRadius: 7))
        .onHover { hovering = $0 }
        .onTapGesture {
            if !selected { bridge.open(sessionId: session.id) }
        }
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
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.primary)
                .lineLimit(1)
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

/// The Assistant's two entries, pinned above the projects: its chat, and My Day with how
/// many things need you now (the same count as the board line).
private struct AssistantSidebarRows: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: AssistantStore

    var body: some View {
        VStack(spacing: 2) {
            row("Assistant", systemImage: "sparkles", selected: bridge.onAssistant && !bridge.showingMyDay,
                count: 0) { bridge.openAssistant() }
            row("My Day", systemImage: "checklist", selected: bridge.showingMyDay,
                count: store.summary.yourCall.count) { bridge.showMyDay() }
        }
        .onAppear { if !store.loaded { bridge.refreshTasks() } }
    }

    private func row(_ title: String, systemImage: String, selected: Bool, count: Int,
                     action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: systemImage)
                    .frame(width: 18)
                    .foregroundStyle(.tint)
                Text(title)
                Spacer()
                if count > 0 {
                    Text("\(count)")
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(.tint.opacity(0.2), in: Capsule())
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(selected ? AnyShapeStyle(.selection.opacity(0.35)) : AnyShapeStyle(.clear),
                        in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
