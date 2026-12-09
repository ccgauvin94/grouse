import SwiftUI

// Context usage (docs/PARITY.md ui.context-breakdown), matching the desktop's ContextRing /
// ContextBreakdown:
//
// * The ring is `CoreListener.onUsage` (already limited to the displayed chat by the core).
// * The breakdown is `GrouseUnstable.contextReport(sessionId:)`, answered on
//   `onContextReport` as the SERVER's raw JSON: {model{contextLimit}, totalTokens,
//   segments[{category,label,tokenCount,contentPreview,parts[]}], autoCompactionPending}.
//   It is silent on failure (goose < 1.58 sends nothing) and is an ESTIMATE for the next
//   request — labelled as such, and it will not match the ring (CONTRACT §5).
// * A report for a chat that is no longer on screen is dropped.

final class ContextStore: ObservableObject {
    struct Part: Identifiable {
        let id: Int
        let label: String
        let tokens: Int64
    }

    struct Segment: Identifiable {
        let id: Int
        let category: String
        let label: String
        let tokens: Int64
        let parts: [Part]
    }

    struct Group: Identifiable {
        var id: String { category }
        let category: String
        var tokens: Int64
        var segments: [Segment]
    }

    struct Report {
        let total: Int64
        let limit: Int64
        let compactionPending: Bool
        let groups: [Group]
    }

    @Published private(set) var used: Int64 = 0
    @Published private(set) var size: Int64 = 0
    @Published private(set) var report: Report?
    @Published private(set) var requested = false

    var fraction: Double {
        size > 0 ? min(1, Double(used) / Double(size)) : 0
    }

    func applyUsage(used: Int64, size: Int64) {
        self.used = used
        self.size = size
    }

    func clear() {
        used = 0
        size = 0
        report = nil
        requested = false
    }

    func markRequested() {
        report = nil
        requested = true
    }

    func applyReport(json: String) {
        guard let data = json.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        let rawSegments = root["segments"] as? [[String: Any]] ?? []
        var groups: [Group] = []
        for (i, raw) in rawSegments.enumerated() {
            let parts = (raw["parts"] as? [[String: Any]] ?? []).enumerated().map { j, part in
                Part(id: j, label: part["label"] as? String ?? "", tokens: int64(part["tokenCount"]))
            }
            let segment = Segment(id: i,
                                  category: raw["category"] as? String ?? "other",
                                  label: raw["label"] as? String ?? "",
                                  tokens: int64(raw["tokenCount"]),
                                  parts: parts)
            // Grouped by category, in order of first appearance.
            if let g = groups.firstIndex(where: { $0.category == segment.category }) {
                groups[g].tokens += segment.tokens
                groups[g].segments.append(segment)
            } else {
                groups.append(Group(category: segment.category, tokens: segment.tokens, segments: [segment]))
            }
        }
        let limit = int64((root["model"] as? [String: Any])?["contextLimit"])
        report = Report(total: int64(root["totalTokens"]),
                        limit: limit,
                        compactionPending: root["autoCompactionPending"] as? Bool ?? false,
                        groups: groups)
    }

    static func categoryLabel(_ category: String) -> String {
        switch category {
        case "system_prompt": return "System prompt"
        case "extension_instructions": return "Extension instructions"
        case "additional_instructions": return "Additional instructions"
        case "turn_context": return "Turn context"
        case "tool_definitions": return "Tool definitions"
        case "deferred_tools": return "Deferred tools"
        case "compaction_summary": return "Compaction summary"
        case "messages": return "Messages"
        default: return category
        }
    }
}

private func int64(_ value: Any?) -> Int64 {
    if let n = value as? NSNumber { return n.int64Value }
    if let s = value as? String, let n = Int64(s) { return n }
    return 0
}

func formatTokens(_ n: Int64) -> String {
    if n >= 1_000_000 { return String(format: "%.1fM", Double(n) / 1_000_000) }
    if n >= 10_000 { return "\(n / 1000)k" }
    if n >= 1000 { return String(format: "%.1fk", Double(n) / 1000) }
    return "\(n)"
}

/// The donut chip. Colours step at 60% and 90%; below 10% it shows one decimal.
struct ContextRing: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ContextStore
    @State private var showing = false

    var body: some View {
        Button {
            showing.toggle()
            if showing { bridge.requestContextReport() }
        } label: {
            HStack(spacing: 5) {
                ZStack {
                    Circle().stroke(.quaternary, lineWidth: 3)
                    Circle()
                        .trim(from: 0, to: store.fraction)
                        .stroke(color, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                }
                .frame(width: 16, height: 16)
                Text(percent).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
        }
        .buttonStyle(.plain)
        .disabled(store.size <= 0)
        .help("\(store.used) / \(store.size) tokens")
        .popover(isPresented: $showing, arrowEdge: .top) {
            ContextBreakdownView(store: store)
        }
    }

    private var percent: String {
        let pct = store.fraction * 100
        return pct < 10 ? String(format: "%.1f%%", pct) : String(format: "%.0f%%", pct)
    }

    private var color: Color {
        switch store.fraction {
        case ..<0.6: return .accentColor
        case ..<0.9: return .orange
        default: return .red
        }
    }
}

struct ContextBreakdownView: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ContextStore
    @State private var expanded: Set<String> = []
    @State private var confirmClear = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Context").font(.headline)
                Spacer()
                Button { bridge.requestContextReport() } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(.borderless)
                    .help("Refresh the breakdown")
            }
            Text("\(formatTokens(store.used)) / \(formatTokens(store.size)) tokens · \(Int((store.fraction * 100).rounded()))%")
                .font(.callout.monospacedDigit())
            HStack {
                Button("Compact") { bridge.send("/compact") }
                    .help("Ask goose to summarise the conversation so far")
                Button("Clear…") { confirmClear = true }
            }
            .controlSize(.small)
            Divider()
            if let report = store.report {
                Text("Estimated for the next request: \(formatTokens(report.total))"
                     + (report.limit > 0 ? " / \(formatTokens(report.limit))" : ""))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                if report.compactionPending {
                    Label("Auto-compaction will run on the next request", systemImage: "exclamationmark.triangle")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(report.groups) { group in
                            groupRow(group, denominator: max(report.total, 1))
                        }
                    }
                }
                .frame(maxHeight: 320)
                Text("An estimate from the server; it will not exactly match the ring.")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            } else if store.requested {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Asking the server…").foregroundStyle(.secondary)
                }
                .font(.caption)
                Text("Older goose servers do not answer this.")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(14)
        .frame(width: 340)
        .confirmationDialog("Clear this chat's context?", isPresented: $confirmClear) {
            Button("Clear", role: .destructive) { bridge.send("/clear") }
        } message: {
            Text("goose forgets the conversation so far. The transcript stays on screen.")
        }
    }

    private func groupRow(_ group: ContextStore.Group, denominator: Int64) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Button {
                if expanded.contains(group.category) {
                    expanded.remove(group.category)
                } else {
                    expanded.insert(group.category)
                }
            } label: {
                HStack {
                    Text(ContextStore.categoryLabel(group.category))
                    Spacer()
                    Text(formatTokens(group.tokens)).monospacedDigit().foregroundStyle(.secondary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .font(.callout)
            ProgressView(value: Double(group.tokens), total: Double(denominator))
                .progressViewStyle(.linear)
                .controlSize(.mini)
            if expanded.contains(group.category) {
                ForEach(group.segments) { segment in
                    HStack {
                        Text(segment.label.isEmpty ? "—" : segment.label).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Text(formatTokens(segment.tokens)).monospacedDigit()
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.leading, 12)
                }
            }
        }
    }
}
