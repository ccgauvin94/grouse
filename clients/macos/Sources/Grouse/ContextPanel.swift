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

/// The donut chip: click for the breakdown, right-click for Compact / Clear.
/// Colours step at 60% and 90%; below 10% it shows one decimal.
struct ContextRing: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ContextStore
    @State private var showing = false
    @State private var hovering = false

    var body: some View {
        Button {
            showing.toggle()
            if showing { bridge.requestContextReport() }
        } label: {
            HStack(spacing: 6) {
                ZStack {
                    Circle().stroke(.quaternary, lineWidth: 3.5)
                    Circle()
                        .trim(from: 0, to: store.fraction)
                        .stroke(color, style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                }
                .frame(width: 18, height: 18)
                Text(percent).font(.callout.monospacedDigit()).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 7)
            .frame(minHeight: 28)
            .background(
                RoundedRectangle(cornerRadius: 8)
                    .fill(Color.primary.opacity(hovering || showing ? 0.08 : 0))
            )
            .contentShape(RoundedRectangle(cornerRadius: 8))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("Context: \(formatTokens(store.used)) of \(formatTokens(store.size)) tokens — click for the breakdown")
        .contextMenu {
            Button("Show Breakdown") {
                showing = true
                bridge.requestContextReport()
            }
            Divider()
            Button("Compact Context") { bridge.compactContext() }
            Button("Clear Context…") { bridge.confirmingClearContext = true }
        }
        .popover(isPresented: $showing, arrowEdge: .top) {
            ContextBreakdownView(store: store) { showing = false }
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
    let dismiss: () -> Void
    @State private var expanded: Set<String> = []

    /// Row heights for the list's frame. A ScrollView in a popover has no height of its
    /// own: given only a maximum it collapses to zero, which is how the breakdown came up
    /// empty with 62 segments in the report. So the height is computed from the rows.
    private static let groupRowHeight: CGFloat = 40
    private static let segmentRowHeight: CGFloat = 19
    private static let maxListHeight: CGFloat = 340

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Context").font(.headline)
                Spacer()
                Button { bridge.requestContextReport() } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(.borderless)
                    .help("Refresh the breakdown")
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("\(formatTokens(store.used)) / \(formatTokens(store.size)) tokens · \(Int((store.fraction * 100).rounded()))%")
                    .font(.callout.monospacedDigit())
                ProgressView(value: store.fraction)
                    .progressViewStyle(.linear)
            }
            HStack {
                Button {
                    bridge.compactContext()
                    dismiss()
                } label: {
                    Label("Compact", systemImage: "arrow.down.right.and.arrow.up.left")
                }
                .help("Ask goose to summarise the conversation so far")
                Button(role: .destructive) {
                    dismiss()
                    bridge.confirmingClearContext = true
                } label: {
                    Label("Clear Context…", systemImage: "trash")
                }
                .help("goose forgets the conversation so far")
            }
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
                if report.groups.isEmpty {
                    Text("The server sent no breakdown for this chat.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(report.groups) { group in
                                groupRow(group, denominator: max(report.total, 1))
                            }
                        }
                        .padding(.trailing, 6)
                    }
                    .frame(height: listHeight(report))
                }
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
        .frame(width: 360)
    }

    private func listHeight(_ report: ContextStore.Report) -> CGFloat {
        let segments = report.groups
            .filter { expanded.contains($0.category) }
            .reduce(0) { $0 + $1.segments.count }
        let rows = CGFloat(report.groups.count) * Self.groupRowHeight
            + CGFloat(segments) * Self.segmentRowHeight
        return min(Self.maxListHeight, rows)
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
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(expanded.contains(group.category) ? 90 : 0))
                        .frame(width: 12)
                    Text(ContextStore.categoryLabel(group.category))
                    Spacer()
                    Text(formatTokens(group.tokens)).monospacedDigit().foregroundStyle(.secondary)
                    Text("\(Int((Double(group.tokens) / Double(denominator) * 100).rounded()))%")
                        .monospacedDigit()
                        .foregroundStyle(.tertiary)
                        .frame(width: 36, alignment: .trailing)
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
                    .padding(.leading, 18)
                }
            }
        }
    }
}
