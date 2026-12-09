import Charts
import GrouseCore
import SwiftUI

// One view per `ItemKind`, matching the desktop client (clients/desktop/ui/ChatPage.qml).
// Every model/tool string is plain text except finished agent/user Markdown (CONTRACT §8).

struct ChatRowView: View {
    @ObservedObject var row: RowModel

    var body: some View {
        switch row.item.kind {
        case .user: UserRowView(row: row)
        case .agent: AgentRowView(row: row)
        case .thought: ThoughtRowView(row: row)
        case .tool: ToolRowView(row: row)
        case .toolGroup: ToolGroupRowView(row: row)
        case .chart: ChartRowView(item: row.item)
        case .mcpApp: McpAppRowView(item: row.item)
        case .file: SharedFileRow(row: row)
        case .error: ErrorRowView(text: row.item.text)
        case .advisor: AdvisorRowView(item: row.item)
        }
    }
}

/// Streaming text is plain; finished text is Markdown, parsed once (RowModel caches it).
struct MessageText: View {
    @ObservedObject var row: RowModel

    var body: some View {
        Group {
            if row.streaming {
                Text(row.item.text)
            } else {
                MarkdownView(blocks: row.markdownBlocks())
            }
        }
        .textSelection(.enabled)
    }
}

// MARK: - User / agent

struct UserRowView: View {
    @ObservedObject var row: RowModel

    var body: some View {
        HStack {
            Spacer(minLength: 60)
            VStack(alignment: .trailing, spacing: 6) {
                let images = row.decodedImages()
                if !images.isEmpty { UserImagesView(images: images) }
                if !row.item.files.isEmpty {
                    VStack(alignment: .trailing, spacing: 4) {
                        ForEach(Array(row.item.files.enumerated()), id: \.offset) { _, file in
                            AttachmentCard(file: file)
                        }
                    }
                }
                if !row.item.text.isEmpty {
                    MessageText(row: row)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(Color.accentColor.opacity(0.18), in: RoundedRectangle(cornerRadius: 10))
                }
            }
            .frame(maxWidth: 560, alignment: .trailing)
        }
        .contextMenu { Button("Copy Message") { copyToPasteboard(row.item.text) } }
    }
}

struct AgentRowView: View {
    @ObservedObject var row: RowModel

    var body: some View {
        HStack {
            MessageText(row: row)
                .frame(maxWidth: 720, alignment: .leading)
            Spacer(minLength: 0)
        }
        .contextMenu { Button("Copy Message") { copyToPasteboard(row.item.text) } }
    }
}

// MARK: - Thinking

struct ThoughtRowView: View {
    @ObservedObject var row: RowModel

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            DisclosureButton(title: "Thinking", systemImage: "brain", expanded: $row.expanded)
            if row.expanded {
                Text(row.item.text)
                    .italic()
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .padding(.leading, 20)
            }
        }
    }
}

// MARK: - Tools

/// Status text shared by tool chips and calls: completed → "✓ done", failed → red "failed",
/// anything else verbatim (e.g. in_progress).
struct ToolStatusText: View {
    let status: String

    var body: some View {
        switch status {
        case "": EmptyView()
        case "completed": Text("✓ done").foregroundStyle(.secondary)
        case "failed": Text("failed").foregroundStyle(.red)
        case "in_progress", "pending":
            HStack(spacing: 4) {
                ProgressView().controlSize(.mini)
                Text(status.replacingOccurrences(of: "_", with: " ")).foregroundStyle(.secondary)
            }
        default: Text(status).foregroundStyle(.secondary)
        }
    }
}

struct ToolRowView: View {
    @ObservedObject var row: RowModel
    private static let outputDisplayLimit = 4000

    var body: some View {
        let item = row.item
        VStack(alignment: .leading, spacing: 6) {
            Button { row.expanded.toggle() } label: {
                HStack(spacing: 6) {
                    Image(systemName: row.expanded ? "chevron.down" : "chevron.right")
                        .font(.caption2)
                        .frame(width: 10)
                    Image(systemName: "wrench.and.screwdriver").font(.caption)
                    Text(title(item)).lineLimit(1)
                    if !item.steps.isEmpty {
                        Text("\(item.steps.count) steps").foregroundStyle(.secondary)
                    }
                    ToolStatusText(status: item.status).font(.caption)
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .font(.callout)

            if row.expanded {
                VStack(alignment: .leading, spacing: 6) {
                    if !item.thought.isEmpty {
                        Text(item.thought).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if !item.steps.isEmpty { SubagentStepsView(steps: item.steps) }
                    let raw = rawText(item)
                    if !raw.isEmpty {
                        MonospaceBox(text: raw, lineLimit: nil)
                    }
                    Button {
                        copyToPasteboard([item.detail, item.output].filter { !$0.isEmpty }.joined(separator: "\n\n"))
                    } label: {
                        Label("Copy output", systemImage: "doc.on.doc").font(.caption)
                    }
                    .buttonStyle(.borderless)
                }
                .padding(.leading, 20)
            }
        }
        .padding(.vertical, 2)
    }

    private func title(_ item: Item) -> String {
        if !item.summary.isEmpty { return item.summary }
        return item.text.isEmpty ? "Tool" : "Tool: \(item.text)"
    }

    private func rawText(_ item: Item) -> String {
        var output = item.output
        if output.count > Self.outputDisplayLimit {
            output = String(output.prefix(Self.outputDisplayLimit)) + "…"
        }
        return [item.detail, output].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }
}

struct ToolGroupRowView: View {
    @ObservedObject var row: RowModel

    var body: some View {
        let item = row.item
        VStack(alignment: .leading, spacing: 6) {
            Button { row.expanded.toggle() } label: {
                HStack(spacing: 6) {
                    Image(systemName: row.expanded ? "chevron.down" : "chevron.right")
                        .font(.caption2)
                        .frame(width: 10)
                    Image(systemName: "wrench.and.screwdriver").font(.caption)
                    Text(title(item)).lineLimit(1)
                    ToolStatusText(status: groupStatus(item)).font(.caption)
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .font(.callout)

            // No call rows are built while collapsed.
            if row.expanded {
                VStack(alignment: .leading, spacing: 10) {
                    if !item.thought.isEmpty {
                        Text(item.thought).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    ForEach(item.calls, id: \.id) { call in
                        VStack(alignment: .leading, spacing: 4) {
                            if !call.thought.isEmpty {
                                Text(call.thought).foregroundStyle(.secondary).textSelection(.enabled)
                            }
                            HStack(spacing: 6) {
                                Text(call.title.isEmpty ? "tool" : call.title).fontWeight(.semibold)
                                ToolStatusText(status: call.status).font(.caption)
                            }
                            let raw = [call.detail, call.output].filter { !$0.isEmpty }.joined(separator: "\n")
                            if !raw.isEmpty { MonospaceBox(text: raw, lineLimit: nil) }
                            if !call.steps.isEmpty { SubagentStepsView(steps: call.steps) }
                        }
                    }
                }
                .padding(.leading, 20)
            }
        }
        .padding(.vertical, 2)
    }

    /// `summary`, else "N × <title>" when every call shares a title, else "N tool calls".
    private func title(_ item: Item) -> String {
        if !item.summary.isEmpty { return item.summary }
        let titles = Set(item.calls.map(\.title))
        if titles.count == 1, let only = titles.first, !only.isEmpty {
            return "\(item.calls.count) × \(only)"
        }
        return "\(item.calls.count) tool calls"
    }

    private func groupStatus(_ item: Item) -> String {
        if item.calls.contains(where: { $0.status == "failed" }) { return "failed" }
        if item.calls.contains(where: { $0.status == "in_progress" || $0.status == "pending" }) {
            return "in_progress"
        }
        return item.status.isEmpty ? (item.calls.isEmpty ? "" : "completed") : item.status
    }
}

struct SubagentStepsView: View {
    let steps: [SubagentStep]

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("subagent").font(.caption).foregroundStyle(.tertiary)
            ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                VStack(alignment: .leading, spacing: 1) {
                    Text("· " + step.name.replacingOccurrences(of: "_", with: " "))
                        .font(.caption.weight(.semibold))
                    if !step.detail.isEmpty {
                        Text(step.detail)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .truncationMode(.middle)
                    }
                }
            }
        }
    }
}

struct MonospaceBox: View {
    let text: String
    let lineLimit: Int?

    var body: some View {
        ScrollView(.vertical) {
            Text(text)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .lineLimit(lineLimit)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
        }
        .frame(maxHeight: 320)
        .fixedSize(horizontal: false, vertical: true)
        .background(.quaternary.opacity(0.3), in: RoundedRectangle(cornerRadius: 6))
    }
}

struct DisclosureButton: View {
    let title: String
    let systemImage: String
    @Binding var expanded: Bool

    var body: some View {
        Button { expanded.toggle() } label: {
            HStack(spacing: 6) {
                Image(systemName: expanded ? "chevron.down" : "chevron.right")
                    .font(.caption2)
                    .frame(width: 10)
                Label(title, systemImage: systemImage)
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Errors and the advisor

struct ErrorRowView: View {
    let text: String

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
            Text(text).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            Button { copyToPasteboard(text) } label: { Image(systemName: "doc.on.doc") }
                .buttonStyle(.borderless)
                .help("Copy this error")
        }
        .font(.callout)
        .padding(10)
        .background(Color.red.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
    }
}

/// `detail` carries the severity (blocker / concern / nit).
struct AdvisorRowView: View {
    let item: Item

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(item.detail.isEmpty ? "Advisor" : "Advisor · \(item.detail.uppercased())")
                .font(.caption.weight(.semibold))
                .foregroundStyle(color)
            Text(item.text).textSelection(.enabled)
        }
        .padding(.leading, 10)
        .padding(.vertical, 4)
        .overlay(alignment: .leading) { Rectangle().fill(color).frame(width: 3) }
    }

    private var color: Color {
        switch item.detail.lowercased() {
        case "blocker": return .red
        case "concern": return .orange
        default: return .secondary
        }
    }
}

// MARK: - MCP apps (inline hosting is a later tier; show what the app is and its state)

struct McpAppRowView: View {
    let item: Item

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "macwindow").font(.caption)
            Text("Visualization: \(item.text.isEmpty ? "app" : item.text)").lineLimit(1)
            ToolStatusText(status: item.status).font(.caption)
            Spacer(minLength: 0)
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .help("MCP apps are not rendered inline on macOS yet")
    }
}

// MARK: - Charts

/// `detail` is a Chart.js-style JSON spec, `text` the title. Drawn natively.
struct ChartRowView: View {
    let item: Item

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let spec = ChartSpec.parse(item.detail) {
                let title = spec.title ?? item.text
                if !title.isEmpty { Text(title).font(.headline) }
                ChartSpecView(spec: spec)
                    .frame(height: spec.isPie ? 240 : 220)
            } else {
                Label("Chart data unavailable", systemImage: "chart.bar.xaxis")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: 640, alignment: .leading)
        .padding(10)
        .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 8))
    }
}

struct ChartSpec {
    struct Point: Identifiable {
        let id: Int
        let series: String
        let label: String
        let x: Double?
        let y: Double
    }

    let type: String
    let title: String?
    let points: [Point]
    let seriesCount: Int

    var isPie: Bool { type == "pie" || type == "doughnut" }

    static func parse(_ json: String) -> ChartSpec? {
        guard let data = json.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let chartData = root["data"] as? [String: Any],
              let datasets = chartData["datasets"] as? [[String: Any]] else { return nil }
        let type = (root["type"] as? String)?.lowercased() ?? "bar"
        let labels = (chartData["labels"] as? [Any])?.map { "\($0)" } ?? []
        let title = ((root["options"] as? [String: Any])?["title"] as? [String: Any])?["text"] as? String
            ?? (((root["options"] as? [String: Any])?["plugins"] as? [String: Any])?["title"] as? [String: Any])?["text"] as? String
        var points: [Point] = []
        for (s, dataset) in datasets.enumerated() {
            let series = (dataset["label"] as? String) ?? "Series \(s + 1)"
            let values = dataset["data"] as? [Any] ?? []
            for (i, value) in values.enumerated() {
                let label = i < labels.count ? labels[i] : "\(i + 1)"
                if let number = number(value) {
                    points.append(Point(id: points.count, series: series, label: label, x: nil, y: number))
                } else if let pair = value as? [String: Any], let y = number(pair["y"] as Any) {
                    points.append(Point(id: points.count, series: series, label: label,
                                        x: number(pair["x"] as Any), y: y))
                }
            }
        }
        guard !points.isEmpty else { return nil }
        return ChartSpec(type: type, title: title, points: points, seriesCount: datasets.count)
    }

    private static func number(_ value: Any) -> Double? {
        if let n = value as? NSNumber { return n.doubleValue }
        if let s = value as? String { return Double(s) }
        return nil
    }
}

struct ChartSpecView: View {
    let spec: ChartSpec

    var body: some View {
        switch spec.type {
        case "pie", "doughnut":
            Chart(spec.points) { point in
                SectorMark(angle: .value("Value", point.y),
                           innerRadius: .ratio(spec.type == "doughnut" ? 0.55 : 0))
                    .foregroundStyle(by: .value("Label", point.label))
            }
        case "line":
            Chart(spec.points) { point in
                LineMark(x: .value("Label", point.label), y: .value("Value", point.y))
                    .foregroundStyle(by: .value("Series", point.series))
                PointMark(x: .value("Label", point.label), y: .value("Value", point.y))
                    .foregroundStyle(by: .value("Series", point.series))
            }
        case "scatter":
            Chart(spec.points) { point in
                PointMark(x: .value("X", point.x ?? Double(point.id)), y: .value("Y", point.y))
                    .foregroundStyle(by: .value("Series", point.series))
            }
        default:
            Chart(spec.points) { point in
                BarMark(x: .value("Label", point.label), y: .value("Value", point.y))
                    .foregroundStyle(by: .value("Series", point.series))
                    .position(by: .value("Series", point.series))
            }
        }
    }
}
