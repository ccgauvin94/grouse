import GrouseCore
import SwiftUI

/// The conversation: transcript, advisor note, composer. Per-chat drafts live in the bridge
/// (keyed by session id) so switching chats never carries text into the wrong one.
struct ChatView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject private var chat: ChatModel
    @State private var draft = ""
    /// The pin mode (AGENTS.md "Scroll is a mode"). Owned here because sending pins.
    @State private var following = true

    init(chat: ChatModel) {
        self.chat = chat
    }

    var body: some View {
        VStack(spacing: 0) {
            TranscriptView(chat: chat, following: $following)

            if let report = bridge.advisorReport {
                AdvisorCard(report: report) { bridge.dismissAdvisorReport() }
            }

            ComposerView(draft: $draft) {
                let text = draft
                draft = ""
                bridge.clearDraft(for: bridge.currentSessionId)
                following = true
                bridge.send(text)
            }
        }
        .navigationTitle(title)
        .onAppear { draft = bridge.draft(for: bridge.currentSessionId) }
        .onChange(of: bridge.currentSessionId) { old, new in
            bridge.saveDraft(draft, for: old)
            draft = bridge.draft(for: new)
            following = true
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                ModelPickerButton(store: bridge.configStore)
            }
            ToolbarItem(placement: .primaryAction) {
                PermissionModeMenu(store: bridge.configStore)
            }
            ToolbarItem(placement: .primaryAction) {
                Button {
                    bridge.cancel()
                } label: {
                    Label("Stop", systemImage: "stop.circle")
                }
                .disabled(!bridge.prompting)
                .help("Stop the running turn")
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

struct ComposerView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @Binding var draft: String
    let onSend: () -> Void
    @FocusState private var focused: Bool

    private var empty: Bool {
        draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        HStack(alignment: .bottom, spacing: 8) {
            ContextRing(store: bridge.contextStore)
                .padding(.bottom, 6)
            TextField(bridge.prompting ? "Queue a message…" : "Message Goose…",
                      text: $draft, axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(1...10)
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
                .focused($focused)
                // Return sends, the way a Mac text field submits; ⌥↩ is the field's own
                // newline, and a pasted paragraph keeps its line breaks. `onSubmit` and not
                // a key handler: it fires after an input method has finished composing, so
                // the Return that picks a candidate does not send half a word.
                .onSubmit {
                    if !empty { onSend() }
                    // Submitting ends the edit; the next message is typed without a click.
                    focused = true
                }

            Button(action: onSend) {
                Image(systemName: "arrow.up.circle.fill").font(.title2)
            }
            .buttonStyle(.plain)
            .disabled(empty)
            .help("Send (↩) · new line (⌥↩)")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(.bar)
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
