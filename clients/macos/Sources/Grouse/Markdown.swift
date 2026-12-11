import AppKit
import SwiftUI

// Markdown for FINISHED model text (a streaming row is drawn as plain text; AGENTS.md:
// never re-parse per token). Block structure is parsed here, line by line; inline syntax
// (emphasis, code spans, links) is Foundation's `inlineOnlyPreservingWhitespace` per block.
//
// Server text is untrusted (CONTRACT §8): links are allowed for http, https and mailto
// only, and anything else is left as inert text. Clicks go through the same check.

enum MarkdownBlock: Equatable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case listItem(marker: String, depth: Int, text: String)
    case quote(String)
    case code(language: String, text: String)
    case table(header: [String], rows: [[String]])
    case rule
}

// MARK: - Link policy

enum LinkPolicy {
    static let allowedSchemes: Set<String> = ["http", "https", "mailto"]

    static func isAllowed(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), allowedSchemes.contains(scheme) else {
            return false
        }
        let raw = url.absoluteString
        return !raw.contains("\\") && !raw.unicodeScalars.contains {
            CharacterSet.whitespacesAndNewlines.contains($0) || CharacterSet.controlCharacters.contains($0)
        }
    }

    /// The `openURL` action every Markdown view installs: allowed links open in the
    /// default handler, everything else is dropped.
    static let openAction = OpenURLAction { url in
        isAllowed(url) ? .systemAction : .discarded
    }
}

// MARK: - Parsing

enum MarkdownParser {
    /// Parse once per finished text; `RowModel.markdownBlocks()` caches the result.
    static func parse(_ text: String) -> [MarkdownBlock] {
        var blocks: [MarkdownBlock] = []
        var paragraph: [String] = []
        var quote: [String] = []
        let lines = text.components(separatedBy: "\n")
        var i = 0

        func flushParagraph() {
            let joined = paragraph.joined(separator: "\n")
            if !joined.trimmingCharacters(in: .whitespaces).isEmpty {
                blocks.append(.paragraph(joined))
            }
            paragraph = []
        }
        func flushQuote() {
            if !quote.isEmpty { blocks.append(.quote(quote.joined(separator: "\n"))) }
            quote = []
        }
        func flushAll() {
            flushParagraph()
            flushQuote()
        }

        while i < lines.count {
            let line = lines[i]

            if let fence = openingFence(line) {
                flushAll()
                var body: [String] = []
                i += 1
                while i < lines.count, !isClosingFence(lines[i], fence: fence) {
                    body.append(lines[i])
                    i += 1
                }
                i += 1 // skip the closing fence (or run off the end: an unclosed fence is still code)
                blocks.append(.code(language: fence.language, text: body.joined(separator: "\n")))
                continue
            }

            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty {
                flushAll()
                i += 1
                continue
            }
            if let heading = heading(line) {
                flushAll()
                blocks.append(heading)
                i += 1
                continue
            }
            if isRule(trimmed) {
                flushAll()
                blocks.append(.rule)
                i += 1
                continue
            }
            if i + 1 < lines.count, trimmed.contains("|"), isTableSeparator(lines[i + 1]) {
                flushAll()
                let header = tableCells(line)
                var rows: [[String]] = []
                i += 2
                while i < lines.count, lines[i].contains("|"),
                      !lines[i].trimmingCharacters(in: .whitespaces).isEmpty {
                    rows.append(tableCells(lines[i]))
                    i += 1
                }
                blocks.append(.table(header: header, rows: rows))
                continue
            }
            if let item = listItem(line) {
                flushAll()
                blocks.append(item)
                i += 1
                continue
            }
            if let quoted = quoteLine(line) {
                flushParagraph()
                quote.append(quoted)
                i += 1
                continue
            }
            flushQuote()
            paragraph.append(line)
            i += 1
        }
        flushAll()
        return blocks
    }

    struct Fence {
        let character: Character
        let length: Int
        let language: String
    }

    /// ``` or ~~~, up to three leading spaces, an optional info word for the language.
    static func openingFence(_ line: String) -> Fence? {
        let indent = line.prefix { $0 == " " }.count
        guard indent <= 3 else { return nil }
        let rest = line.dropFirst(indent)
        guard let first = rest.first, first == "`" || first == "~" else { return nil }
        let run = rest.prefix { $0 == first }.count
        guard run >= 3 else { return nil }
        let info = rest.dropFirst(run).trimmingCharacters(in: .whitespaces)
        if first == "`", info.contains("`") { return nil }
        let language = info.split(separator: " ").first.map(String.init) ?? ""
        return Fence(character: first, length: run, language: language)
    }

    /// Only the same character, at least as long, with nothing but whitespace after.
    static func isClosingFence(_ line: String, fence: Fence) -> Bool {
        let indent = line.prefix { $0 == " " }.count
        guard indent <= 3 else { return false }
        let rest = line.dropFirst(indent)
        let run = rest.prefix { $0 == fence.character }.count
        guard run >= fence.length else { return false }
        return rest.dropFirst(run).trimmingCharacters(in: .whitespaces).isEmpty
    }

    static func heading(_ line: String) -> MarkdownBlock? {
        let indent = line.prefix { $0 == " " }.count
        guard indent <= 3 else { return nil }
        let rest = line.dropFirst(indent)
        let level = rest.prefix { $0 == "#" }.count
        guard (1...6).contains(level) else { return nil }
        let after = rest.dropFirst(level)
        guard after.isEmpty || after.first == " " else { return nil }
        var text = after.trimmingCharacters(in: .whitespaces)
        // Optional closing hashes.
        while text.hasSuffix("#") { text.removeLast() }
        return .heading(level: level, text: text.trimmingCharacters(in: .whitespaces))
    }

    static func isRule(_ trimmed: String) -> Bool {
        let chars = trimmed.filter { $0 != " " }
        guard chars.count >= 3, let first = chars.first, "-*_".contains(first) else { return false }
        return chars.allSatisfy { $0 == first }
    }

    static func listItem(_ line: String) -> MarkdownBlock? {
        let leading = line.prefix { $0 == " " || $0 == "\t" }
        let depth = leading.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) } / 2
        let rest = line.dropFirst(leading.count)
        var marker: String?
        var body = Substring("")
        if let first = rest.first, "-*+".contains(first), rest.dropFirst().first == " " {
            marker = "•"
            body = rest.dropFirst(2)
        } else {
            let digits = rest.prefix { $0.isNumber }
            let after = rest.dropFirst(digits.count)
            if !digits.isEmpty, digits.count <= 9, let delim = after.first, delim == "." || delim == ")",
               after.dropFirst().first == " " {
                marker = "\(digits)."
                body = after.dropFirst(2)
            }
        }
        guard let marker else { return nil }
        var text = String(body)
        var shown = marker
        // GFM task list.
        if text.hasPrefix("[ ] ") {
            shown = "☐"
            text.removeFirst(4)
        } else if text.lowercased().hasPrefix("[x] ") {
            shown = "☑"
            text.removeFirst(4)
        }
        return .listItem(marker: shown, depth: min(depth, 6), text: text)
    }

    static func quoteLine(_ line: String) -> String? {
        let indent = line.prefix { $0 == " " }.count
        guard indent <= 3 else { return nil }
        let rest = line.dropFirst(indent)
        guard rest.first == ">" else { return nil }
        let body = rest.dropFirst()
        return String(body.first == " " ? body.dropFirst() : body)
    }

    static func isTableSeparator(_ line: String) -> Bool {
        let cells = tableCells(line)
        guard !cells.isEmpty else { return false }
        return cells.allSatisfy { cell in
            let c = cell.trimmingCharacters(in: .whitespaces)
            return !c.isEmpty && c.contains("-") && c.allSatisfy { $0 == "-" || $0 == ":" }
        }
    }

    static func tableCells(_ line: String) -> [String] {
        var t = line.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("|") { t.removeFirst() }
        if t.hasSuffix("|") { t.removeLast() }
        return t.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    /// Inline Markdown for one block, with disallowed links stripped to plain text.
    static func inline(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace,
            failurePolicy: .returnPartiallyParsedIfPossible
        )
        guard var attributed = try? AttributedString(markdown: text, options: options) else {
            return AttributedString(text)
        }
        for run in attributed.runs {
            if let url = run.link, !LinkPolicy.isAllowed(url) {
                attributed[run.range].link = nil
            }
        }
        return attributed
    }
}

// MARK: - Views

/// Finished Markdown, drawn as one view per block.
struct MarkdownView: View {
    let blocks: [MarkdownBlock]
    @Environment(\.chatTextSize) private var size

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
        }
        .environment(\.openURL, LinkPolicy.openAction)
    }

    @ViewBuilder
    private func blockView(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(MarkdownParser.inline(text))
                .font(headingFont(level))
                .padding(.top, level <= 2 ? 4 : 2)
        case .paragraph(let text):
            Text(MarkdownParser.inline(text))
        case .listItem(let marker, let depth, let text):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(marker)
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 14, alignment: .trailing)
                Text(MarkdownParser.inline(text))
            }
            .padding(.leading, CGFloat(depth) * 16)
        case .quote(let text):
            Text(MarkdownParser.inline(text))
                .foregroundStyle(.secondary)
                .padding(.leading, 10)
                .overlay(alignment: .leading) {
                    Rectangle().fill(.quaternary).frame(width: 3)
                }
        case .code(let language, let text):
            CodeBlockView(language: language, code: text)
        case .table(let header, let rows):
            MarkdownTableView(header: header, rows: rows)
        case .rule:
            Divider()
        }
    }

    /// Relative to the chat text size, in the same proportions as the system styles they
    /// replaced (title2 17, title3 15, headline 13 bold, subheadline 11 at a 13 pt body).
    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: return .system(size: size * 17 / 13, weight: .semibold)
        case 2: return .system(size: size * 15 / 13, weight: .semibold)
        case 3: return .system(size: size, weight: .bold)
        default: return .system(size: size * 11 / 13, weight: .semibold)
        }
    }
}

/// A fenced code pane: language header, copy button, no wrapping, height capped at 400.
struct CodeBlockView: View {
    let language: String
    let code: String
    @State private var copied = false
    @Environment(\.chatTextSize) private var size

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language.isEmpty ? "code" : language)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    copyToPasteboard(code)
                    copied = true
                    DispatchQueue.main.asyncAfter(deadline: .now() + 2) { copied = false }
                } label: {
                    Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
                        .font(.caption)
                }
                .buttonStyle(.borderless)
                .help("Copy code")
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(.quaternary.opacity(0.6))

            ScrollView([.horizontal, .vertical]) {
                Text(code)
                    .font(.system(size: size * 12 / 13, design: .monospaced))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: true, vertical: true)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 400)
            .fixedSize(horizontal: false, vertical: true)
        }
        .background(.quaternary.opacity(0.3), in: RoundedRectangle(cornerRadius: 6))
        .clipShape(RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.quaternary))
    }
}

struct MarkdownTableView: View {
    let header: [String]
    let rows: [[String]]

    var body: some View {
        ScrollView(.horizontal) {
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
                GridRow {
                    ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                        Text(MarkdownParser.inline(cell)).fontWeight(.semibold)
                    }
                }
                Divider()
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    GridRow {
                        ForEach(0..<header.count, id: \.self) { col in
                            Text(MarkdownParser.inline(col < row.count ? row[col] : ""))
                        }
                    }
                }
            }
            .padding(8)
        }
        .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 6))
    }
}

func copyToPasteboard(_ text: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
}
