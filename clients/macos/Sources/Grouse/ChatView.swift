import AppKit
import GrouseCore
import SwiftUI

/// The conversation: transcript, advisor note, composer. Per-chat drafts live in the bridge
/// (keyed by session id) so switching chats never carries text into the wrong one.
struct ChatView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject private var chat: ChatModel
    @State private var draft = ""
    /// Files picked for the next message. Not carried to another chat: a file meant for
    /// one conversation must not be sent into the next one opened.
    @State private var attachments: [URL] = []
    /// The pin mode (AGENTS.md "Scroll is a mode"). Owned here because sending pins.
    @State private var following = true
    /// The chat's artifacts shelf sheet (gh#123).
    @State private var showingArtifacts = false

    init(chat: ChatModel) {
        self.chat = chat
    }

    var body: some View {
        VStack(spacing: 0) {
            if bridge.onAssistant {
                AssistantBoardBar(store: bridge.assistant)
            }
            TranscriptView(chat: chat, following: $following)

            if let report = bridge.advisorReport {
                AdvisorCard(report: report) { bridge.dismissAdvisorReport() }
            }

            ComposerView(draft: $draft, attachments: $attachments) {
                let text = draft
                let files = attachments
                draft = ""
                attachments = []
                bridge.clearDraft(for: bridge.currentSessionId)
                following = true
                bridge.send(text, attachments: files)
            }
        }
        .navigationTitle(title)
        .onAppear { draft = bridge.draft(for: bridge.currentSessionId) }
        .onChange(of: bridge.currentSessionId) { old, new in
            bridge.saveDraft(draft, for: old)
            draft = bridge.draft(for: new)
            attachments = []
            following = true
        }
        .confirmationDialog("Clear this chat's context?", isPresented: $bridge.confirmingClearContext) {
            Button("Clear Context", role: .destructive) { bridge.clearContext() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("goose forgets the conversation so far. The transcript stays on screen.")
        }
        .sheet(isPresented: $showingArtifacts) {
            ArtifactsSheet()
        }
        // The model picker and Stop live in the composer, next to what they act on.
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    showingArtifacts = true
                } label: {
                    Label("Files", systemImage: "folder")
                }
                .help("Files and images in this chat")
            }
            ToolbarItem(placement: .primaryAction) {
                // Click: fetch what changed. The arrow (or Chat ▸ Full Reload, ⇧⌘R):
                // replay the whole chat from the server.
                Menu {
                    Button("Reload Changes") { bridge.reloadChat(full: false) }
                    Button("Full Reload from Server") { bridge.reloadChat(full: true) }
                } label: {
                    Label("Reload", systemImage: "arrow.clockwise")
                } primaryAction: {
                    bridge.reloadChat(full: false)
                }
                .help("Reload this chat (⌘R) · full reload from the menu (⇧⌘R)")
            }
            ToolbarItem(placement: .primaryAction) {
                PermissionModeMenu(store: bridge.configStore)
            }
            ToolbarItem(placement: .primaryAction) {
                // Downloads are reported per request id (and per chat) by on_file; their
                // finished bytes are local cache files the OS can open directly.
                Menu {
                    if bridge.orderedFileTransfers.isEmpty {
                        Text("No file downloads")
                    }
                    ForEach(bridge.orderedFileTransfers) { transfer in
                        Button {
                            if transfer.state == "saved" {
                                bridge.openFile(path: transfer.localPath)
                            }
                        } label: {
                            Label("\(transfer.name) — \(transfer.state)",
                                  systemImage: transfer.state == "saved" ? "doc.fill"
                                                                         : "arrow.down.circle")
                        }
                        .disabled(transfer.state != "saved")
                    }
                } label: {
                    Image(systemName: "arrow.down.circle")
                }
                .help("File downloads")
            }
        }
    }

    private var title: String {
        bridge.sessions.first { $0.id == bridge.currentSessionId }?.title ?? "Chat"
    }
}

/// The transcript and its scroll behaviour (AGENTS.md "Scroll is a mode",
/// docs/TRANSCRIPT_MODEL.md "Windows"):
///
/// * `following` is a MODE. While on, the view re-pins to the end every time the end moves
///   (a row lands, a row grows, the viewport resizes) — one scroll is never enough.
/// * Only the reader changes it: a user scroll turns it off while it happens, and when the
///   scroll SETTLES it becomes "is the view at the end". Programmatic scrolls never count.
/// * Sending, opening a chat and that chat's FIRST paint pin. A later paint of the same chat
///   (a catch-up the core repainted, a merge gap, a reload) pins only a reader who was
///   already following: forcing it yanked anyone who had scrolled up. There is no read marker.
/// * Near the top, older history is requested; the page lands as one prepend and the view
///   is re-anchored on the id that was on top, never an index.
/// * Re-pins are coalesced to one per run-loop turn and capped per second: a layout that
///   never settles (e.g. a scroller toggling the content width) degrades to "not following"
///   instead of a frozen main thread.
struct TranscriptView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var chat: ChatModel
    @Binding var following: Bool

    @State private var position = ScrollPosition(edge: .bottom)
    @State private var atEnd = true
    @State private var pinScheduled = false
    @State private var pinWindowStart = Date.distantPast
    @State private var pinsInWindow = 0
    /// The chat whose first paint has landed. A paint for any other chat is an open.
    @State private var paintedSession = ""
    @AppStorage(ChatTextSize.key) private var textSize = ChatTextSize.standard

    private static let endSlack: CGFloat = 24
    private static let loadOlderThreshold: CGFloat = 160
    private static let maxPinsPerSecond = 40

    struct Metrics: Equatable {
        var contentHeight: CGFloat
        var viewportHeight: CGFloat
        var top: CGFloat
        var distanceToEnd: CGFloat
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                if chat.hasOlder {
                    OlderHistoryHeader(loading: chat.loadingOlder) { bridge.loadOlder() }
                }
                ForEach(chat.rows) { row in
                    ChatRowView(row: row)
                }
                if bridge.prompting {
                    WorkingFooter(newest: chat.newestRow)
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            // Every text without its own style takes the reader's size; Markdown headings
            // and code derive theirs from `chatTextSize`. Tool chips keep their small sizes.
            .font(.system(size: CGFloat(textSize)))
            .environment(\.chatTextSize, CGFloat(textSize))
        }
        .scrollPosition($position)
        .defaultScrollAnchor(.bottom)
        .onScrollGeometryChange(for: Metrics.self) { geo in
            Metrics(contentHeight: geo.contentSize.height,
                    viewportHeight: geo.containerSize.height,
                    top: geo.visibleRect.minY,
                    distanceToEnd: geo.contentSize.height - geo.visibleRect.maxY)
        } action: { old, new in
            atEnd = new.distanceToEnd <= Self.endSlack
            if following, new.contentHeight != old.contentHeight || new.viewportHeight != old.viewportHeight {
                requestPin()
            }
            if !following, new.top < Self.loadOlderThreshold, new.contentHeight > new.viewportHeight {
                bridge.loadOlder()
            }
        }
        .onScrollPhaseChange { old, new in
            switch new {
            case .tracking, .interacting:
                following = false
            case .idle where old == .interacting || old == .decelerating || old == .tracking:
                // Decide on SETTLE: following again only if the reader left it at the end.
                following = atEnd
            default:
                break
            }
        }
        .onChange(of: chat.rows.count) { _, _ in if following { requestPin() } }
        .onChange(of: chat.paintCount) { _, _ in
            if paintedSession != bridge.currentSessionId {
                paintedSession = bridge.currentSessionId
                following = true
            }
            if following { requestPin() }
        }
        .onChange(of: chat.prependAnchorId) { _, anchor in
            if following {
                requestPin()
            } else if let anchor {
                position.scrollTo(id: anchor, anchor: .top)
            }
        }
        .onChange(of: following) { _, now in if now { requestPin() } }
        .onChange(of: textSize) { _, _ in if following { requestPin() } }
        .overlay(alignment: .bottomTrailing) {
            if !atEnd && !following {
                Button {
                    following = true
                } label: {
                    Image(systemName: "arrow.down")
                        .font(.body.weight(.semibold))
                        .padding(9)
                        .background(.regularMaterial, in: Circle())
                        .overlay(Circle().strokeBorder(.quaternary))
                }
                .buttonStyle(.plain)
                .padding(14)
                .help("Jump to the newest message")
            }
        }
    }

    /// One re-pin per run-loop turn, without animation (an animation lands on the end as it
    /// was measured when it started, which a growing row has already moved).
    private func requestPin() {
        guard !pinScheduled else { return }
        let now = Date()
        if now.timeIntervalSince(pinWindowStart) > 1 {
            pinWindowStart = now
            pinsInWindow = 0
        }
        pinsInWindow += 1
        guard pinsInWindow <= Self.maxPinsPerSecond else {
            if pinsInWindow == Self.maxPinsPerSecond + 1 {
                NSLog("grouse.scroll: re-pin limit hit (%d/s); layout is not settling, pin paused",
                      Self.maxPinsPerSecond)
            }
            return
        }
        pinScheduled = true
        DispatchQueue.main.async {
            pinScheduled = false
            if following { position.scrollTo(edge: .bottom) }
        }
    }
}

struct OlderHistoryHeader: View {
    let loading: Bool
    let onLoad: () -> Void

    var body: some View {
        HStack {
            Spacer()
            if loading {
                ProgressView().controlSize(.small)
                Text("Loading older messages…").foregroundStyle(.secondary)
            } else {
                Button("Load older messages", action: onLoad).buttonStyle(.link)
            }
            Spacer()
        }
        .font(.caption)
        .padding(.vertical, 4)
    }
}

/// "Working…" while a turn runs — hidden when the newest row already says what is happening
/// (it has a summary label and is live).
struct WorkingFooter: View {
    let newest: RowModel?

    var body: some View {
        if let newest {
            WorkingFooterRow(newest: newest)
        } else {
            WorkingIndicator()
        }
    }
}

private struct WorkingFooterRow: View {
    @ObservedObject var newest: RowModel

    var body: some View {
        let item = newest.item
        let labelled = !item.summary.isEmpty
        let live = item.status == "in_progress" || item.calls.contains { $0.status == "in_progress" }
        if !(labelled && live) {
            WorkingIndicator()
        }
    }
}

private struct WorkingIndicator: View {
    var body: some View {
        HStack(spacing: 6) {
            ProgressView().controlSize(.small)
            Text("Working…").foregroundStyle(.secondary)
        }
        .font(.callout)
    }
}

/// The message box: attachments, the text, then a row of controls under it —
/// attach, model, context, and one round button that is Send, or Stop while a reply runs
/// and nothing is typed (typing turns it back into Send, which queues behind the turn).
struct ComposerView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @Binding var draft: String
    @Binding var attachments: [URL]
    let onSend: () -> Void
    @FocusState private var focused: Bool
    @State private var pasteMonitor = PasteMonitor()

    /// The slash commands that match what is typed after `/` (recipe commands and the
    /// local `/advisor` arrive through `bridge.commands` as full records — gh#125).
    private var slashMatches: [SlashCommand] {
        let text = draft
        guard text.hasPrefix("/"), !text.contains(" "), text.count >= 2 else { return [] }
        let prefix = text.dropFirst().lowercased()
        return bridge.commands
            .filter { Self.commandName($0).lowercased().hasPrefix(prefix) }
            .prefix(6)
            .map { $0 }
    }

    /// A command's name without its `/`: goose advertises names bare, but tolerate a
    /// server that includes the slash so the composer never draws `//command`.
    private static func commandName(_ cmd: SlashCommand) -> String {
        cmd.name.hasPrefix("/") ? String(cmd.name.dropFirst()) : cmd.name
    }

    private var hasText: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var canSend: Bool { hasText || !attachments.isEmpty }
    private var showsStop: Bool { bridge.prompting && !canSend }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !attachments.isEmpty {
                AttachmentChips(attachments: $attachments)
            }
            if !slashMatches.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(slashMatches.enumerated()), id: \.offset) { pair in
                        let cmd = pair.element
                        Button {
                            draft = "/" + Self.commandName(cmd) + " "
                            focused = true
                        } label: {
                            VStack(alignment: .leading, spacing: 1) {
                                Text("/" + Self.commandName(cmd)
                                     + (cmd.hint.isEmpty ? "" : " " + cmd.hint))
                                    .font(.callout)
                                if !cmd.description.isEmpty {
                                    Text(cmd.description)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                    }
                }
                .padding(.vertical, 4)
                .background(RoundedRectangle(cornerRadius: 8).fill(.quaternary.opacity(0.5)))
            }
            TextField(bridge.prompting ? "Queue a message…" : "Message Goose…",
                      text: $draft, axis: .vertical)
                .textFieldStyle(.plain)
                .font(.system(size: 14))
                .lineLimit(1...12)
                .focused($focused)
                // Return sends, the way a Mac text field submits; ⌥↩ is the field's own
                // newline. `onSubmit` and not a key handler: it fires after an input method
                // has finished composing, so the Return that picks a candidate does not send.
                .onSubmit {
                    if canSend { onSend() }
                    // Submitting ends the edit; the next message is typed without a click.
                    focused = true
                }

            HStack(spacing: 6) {
                Button(action: pickFiles) {
                    Image(systemName: "paperclip")
                        .font(.system(size: 14, weight: .medium))
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(ComposerChipStyle())
                .help("Attach files or images (or drop or paste them here)")

                ModelPickerButton(store: bridge.configStore)
                    .buttonStyle(ComposerChipStyle())
                    .font(.callout)
                    .frame(maxWidth: 360, alignment: .leading)

                Spacer(minLength: 8)

                ContextRing(store: bridge.contextStore)

                SendStopButton(mode: showsStop ? .stop : .send,
                               enabled: showsStop || canSend) {
                    if showsStop { bridge.cancel() } else { onSend() }
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 12)
        .padding(.bottom, 10)
        // A click on the box's empty space focuses the text. The gesture is on the
        // BACKGROUND, under the controls, so it can never take a button's click.
        .background {
            RoundedRectangle(cornerRadius: 16)
                .fill(.quaternary.opacity(0.55))
                .onTapGesture { focused = true }
        }
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.separator.opacity(0.6)).allowsHitTesting(false))
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 12)
        .dropDestination(for: URL.self) { urls, _ in
            add(urls)
            return true
        }
        .onAppear {
            focused = true
            // ⌘V with a screenshot, an image or copied files attaches them; a paste with
            // text in it is left to the text field.
            pasteMonitor.start {
                guard focused, Attachments.pasteIsAttachment(.general) else { return false }
                let urls = Attachments.fromPasteboard(.general)
                guard !urls.isEmpty else { return false }
                add(urls)
                return true
            }
        }
        .onDisappear { pasteMonitor.stop() }
    }

    private func pickFiles() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.prompt = "Attach"
        panel.begin { response in
            guard response == .OK else { return }
            add(panel.urls)
            focused = true
        }
    }

    private func add(_ urls: [URL]) {
        for url in urls where url.isFileURL && !attachments.contains(url) {
            attachments.append(url)
        }
    }
}

/// The files waiting to go with the next message, each removable.
private struct AttachmentChips: View {
    @Binding var attachments: [URL]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(attachments, id: \.self) { url in
                    HStack(spacing: 6) {
                        if Attachments.isImage(url), let thumb = NSImage(contentsOf: url) {
                            Image(nsImage: thumb)
                                .resizable()
                                .aspectRatio(contentMode: .fill)
                                .frame(width: 22, height: 22)
                                .clipShape(RoundedRectangle(cornerRadius: 4))
                        } else {
                            Image(systemName: "doc")
                                .foregroundStyle(.secondary)
                        }
                        Text(url.lastPathComponent)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: 200, alignment: .leading)
                        Button {
                            attachments.removeAll { $0 == url }
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .help("Remove \(url.lastPathComponent)")
                    }
                    .font(.callout)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.quaternary, in: Capsule())
                    .help(url.path)
                }
            }
        }
    }
}

/// A quiet rounded button for the composer's control row; shaded on hover and press.
private struct ComposerChipStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        ChipBody(configuration: configuration)
    }

    private struct ChipBody: View {
        let configuration: Configuration
        @State private var hovering = false
        @Environment(\.isEnabled) private var enabled

        var body: some View {
            configuration.label
                .lineLimit(1)
                .foregroundStyle(enabled ? .primary : .tertiary)
                .padding(.horizontal, 6)
                .frame(minHeight: 28)
                .background(
                    RoundedRectangle(cornerRadius: 8)
                        .fill(Color.primary.opacity(configuration.isPressed ? 0.14 : hovering ? 0.08 : 0))
                )
                .contentShape(RoundedRectangle(cornerRadius: 8))
                .onHover { hovering = $0 }
        }
    }
}

/// The composer's round action button: an arrow to send, a square to stop.
private struct SendStopButton: View {
    enum Mode { case send, stop }
    let mode: Mode
    let enabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                Circle()
                    .fill(fill)
                Image(systemName: mode == .stop ? "stop.fill" : "arrow.up")
                    .font(.system(size: mode == .stop ? 13 : 16, weight: .bold))
                    .foregroundStyle(glyph)
            }
            .frame(width: 34, height: 34)
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .help(mode == .stop ? "Stop the reply (⌘.)" : "Send (↩) · new line (⌥↩)")
        .animation(.easeOut(duration: 0.12), value: mode)
    }

    private var fill: AnyShapeStyle {
        if !enabled { return AnyShapeStyle(.quaternary) }
        return mode == .stop ? AnyShapeStyle(.primary) : AnyShapeStyle(Color.accentColor)
    }

    private var glyph: AnyShapeStyle {
        if !enabled { return AnyShapeStyle(.tertiary) }
        return mode == .stop ? AnyShapeStyle(.background) : AnyShapeStyle(Color.white)
    }
}

/// The advisor's review of the turn that just ended. Outside the transcript on purpose: it
/// describes the turn, and replayed as history it would have the advisor reviewing itself.
struct AdvisorCard: View {
    let report: AdvisorReport
    let onDismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "checkmark.seal").foregroundStyle(.tint)
                Text("Advisor").font(.caption.weight(.semibold))
                Spacer()
                Button(action: onDismiss) {
                    Image(systemName: "xmark").font(.caption2)
                }
                .buttonStyle(.plain)
                .help("Dismiss")
            }
            ScrollView {
                Text(report.text)
                    .font(.caption)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 150)
        }
        .padding(10)
        .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        .overlay(alignment: .leading) {
            Rectangle().fill(Color.accentColor).frame(width: 3)
        }
        .padding(.horizontal, 14)
        .padding(.top, 6)
    }
}

struct PermissionSheet: View {
    let prompt: PermissionPrompt
    let chatTitle: String
    let owner: String
    let remaining: Int
    let onAnswer: (String, String?) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Tool approval").font(.headline)
            // A prompt is meaningless without its provenance: the core now stamps the
            // session and the owning wire so a roam peer cannot impersonate the main one.
            Text("\(chatTitle) · \(owner)")
                .font(.caption)
                .foregroundStyle(.tertiary)
                .lineLimit(2)
            if remaining > 1 {
                Text("\(remaining) approvals waiting")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Text(prompt.request.title)
                .font(.callout)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
            if !prompt.request.detail.isEmpty {
                ScrollView {
                    Text(prompt.request.detail)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 160)
            }
            Divider()
            // The SERVER decides what the answers are; this only labels them. A hardcoded
            // allow/deny pair is what made the KDE dialog offer nothing but "Deny".
            ForEach(prompt.request.options, id: \.optionId) { option in
                Button(pretty(option)) { onAnswer(prompt.id, option.optionId) }
                    .frame(maxWidth: .infinity)
            }
            Button("Cancel") { onAnswer(prompt.id, nil) }
                .keyboardShortcut(.cancelAction)
                .frame(maxWidth: .infinity)
        }
        .padding(18)
        .frame(width: 420)
        // Dismissal without an explicit choice would leave the core's responder parked.
        .interactiveDismissDisabled()
    }

    private func pretty(_ option: PermissionOption) -> String {
        switch option.kind {
        case "allow_once": return "Allow once"
        case "allow_always": return "Always allow"
        case "reject_once": return "Deny"
        case "reject_always": return "Always deny"
        default: return option.name
        }
    }
}

/// A ⌘V watcher for the composer. SwiftUI's text field takes paste itself and drops an
/// image on the floor, so the key is seen first here; `handle` returns true when it took
/// the paste (the event is then swallowed) and false to let the field paste text.
final class PasteMonitor {
    private var token: Any?

    func start(_ handle: @escaping () -> Bool) {
        stop()
        token = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if mods == .command, event.charactersIgnoringModifiers?.lowercased() == "v", handle() {
                return nil
            }
            return event
        }
    }

    func stop() {
        if let token { NSEvent.removeMonitor(token) }
        token = nil
    }

    deinit { stop() }
}
