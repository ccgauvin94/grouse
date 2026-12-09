import AppKit
import GrouseCore
import SwiftUI

// Files in the transcript: prompt attachments (user rows), prompt images (user rows), and
// server-shared file references (file rows), which download through the core.
//
// The kind table and size format MUST match the desktop (transcriptprojection.cpp
// attachmentKind/humanBytes) and Android; the inline-image rule MUST match Android's
// `isInlineImage` (docs/PARITY.md ui.fileInlineImage).

enum FileKind {
    static func kind(mime: String, name: String) -> String {
        let m = mime.lowercased()
        let ext = name.split(separator: ".").last.map { $0.lowercased() } ?? ""
        if m == "application/pdf" || ext == "pdf" { return "PDF" }
        if m.contains("wordprocessingml") || m == "application/msword" || m.contains("opendocument.text")
            || ["doc", "docx", "odt", "rtf", "pages"].contains(ext) { return "Document" }
        if m.contains("spreadsheetml") || m == "application/vnd.ms-excel"
            || m.contains("opendocument.spreadsheet") || m == "text/csv"
            || ["xls", "xlsx", "ods", "csv", "numbers"].contains(ext) { return "Spreadsheet" }
        if m.contains("presentationml") || m == "application/vnd.ms-powerpoint"
            || m.contains("opendocument.presentation")
            || ["ppt", "pptx", "odp", "key"].contains(ext) { return "Presentation" }
        if m.hasPrefix("image/") { return "Image" }
        if m.hasPrefix("audio/") { return "Audio" }
        if m.hasPrefix("video/") { return "Video" }
        if m.contains("zip") || m.contains("gzip") || m.contains("tar")
            || ["zip", "gz", "tar", "7z", "rar", "bz2", "xz"].contains(ext) { return "Archive" }
        if m.contains("json") || m.contains("javascript") || m.contains("xml") || m.contains("html")
            || ["json", "js", "ts", "xml", "html", "css", "py", "rs", "cpp", "sh", "yaml", "yml"].contains(ext) {
            return "Code"
        }
        if m.hasPrefix("text/") || ["txt", "md", "log"].contains(ext) { return "Text" }
        return "File"
    }

    /// SF Symbol for the same classification.
    static func symbol(kind: String) -> String {
        switch kind {
        case "PDF": return "doc.richtext"
        case "Document": return "doc.text"
        case "Spreadsheet": return "tablecells"
        case "Presentation": return "rectangle.on.rectangle"
        case "Image": return "photo"
        case "Audio": return "waveform"
        case "Video": return "film"
        case "Archive": return "archivebox"
        case "Code": return "chevron.left.forwardslash.chevron.right"
        case "Text": return "doc.plaintext"
        default: return "doc"
        }
    }

    /// "812 B" / "106 KB" / "25.3 MB"; empty for unknown (`<= 0`), never "0 B".
    static func humanBytes(_ bytes: UInt64) -> String {
        guard bytes > 0 else { return "" }
        if bytes < 1024 { return "\(bytes) B" }
        let units = ["KB", "MB", "GB", "TB"]
        var value = Double(bytes) / 1024
        var unit = 0
        while value >= 1024, unit < 3 {
            value /= 1024
            unit += 1
        }
        let whole = value == value.rounded(.down)
        let number = (value >= 100 || whole) ? String(format: "%.0f", value) : String(format: "%.1f", value)
        return "\(number) \(units[unit])"
    }

    /// "PDF · 106 KB", or the kind alone when the size is unknown.
    static func subtitle(mime: String, name: String, bytes: UInt64) -> String {
        let kind = kind(mime: mime, name: name)
        let size = humanBytes(bytes)
        return size.isEmpty ? kind : "\(kind) · \(size)"
    }

    private static let inlineImageTypes: Set<String> = [
        "png", "jpeg", "jpg", "gif", "webp", "bmp", "heic", "heif", "avif",
    ]
    static let inlineImageMaxBytes: UInt64 = 8 * 1024 * 1024

    /// Android `isInlineImage`: an image MIME (before any `;`) from the list, or — with no
    /// MIME — an extension from the same list; at most 8 MiB (unknown size passes); no SVG.
    static func isInlineImage(mime: String, name: String, bytes: UInt64) -> Bool {
        guard bytes <= inlineImageMaxBytes else { return false }
        let base = mime.split(separator: ";").first.map {
            $0.trimmingCharacters(in: .whitespaces).lowercased()
        } ?? ""
        if !base.isEmpty {
            guard base.hasPrefix("image/") else { return false }
            return inlineImageTypes.contains(String(base.dropFirst("image/".count)))
        }
        let ext = name.split(separator: ".").last.map { $0.lowercased() } ?? ""
        return inlineImageTypes.contains(ext)
    }
}

/// A prompt attachment on a user row: icon, name (middle-truncated), "Kind · size".
struct AttachmentCard: View {
    let file: UploadedFile

    var body: some View {
        let kind = FileKind.kind(mime: file.mime, name: file.name)
        HStack(spacing: 8) {
            Image(systemName: FileKind.symbol(kind: kind))
                .font(.title3)
                .foregroundStyle(.secondary)
                .frame(width: 22)
            VStack(alignment: .leading, spacing: 1) {
                Text(file.name).lineLimit(1).truncationMode(.middle)
                Text(FileKind.subtitle(mime: file.mime, name: file.name, bytes: file.bytes))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(maxWidth: 280, alignment: .leading)
        .background(.background.opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.quaternary))
    }
}

/// Prompt images on a user row: 140 pt high, at most 180 pt wide; a click opens a viewer.
struct UserImagesView: View {
    let images: [NSImage]
    @State private var viewing: NSImage?

    var body: some View {
        HStack(spacing: 6) {
            ForEach(Array(images.enumerated()), id: \.offset) { _, image in
                Image(nsImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .frame(maxWidth: 180, maxHeight: 140)
                    .clipShape(RoundedRectangle(cornerRadius: 6))
                    .onTapGesture { viewing = image }
                    .help("Click to enlarge")
            }
        }
        .sheet(item: Binding(
            get: { viewing.map(IdentifiedImage.init) },
            set: { viewing = $0?.image }
        )) { item in
            ImageViewer(image: item.image)
        }
    }
}

struct IdentifiedImage: Identifiable {
    let image: NSImage
    var id: ObjectIdentifier { ObjectIdentifier(image) }
}

/// Full-size viewer; click or Esc closes it.
struct ImageViewer: View {
    let image: NSImage
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Image(nsImage: image)
            .resizable()
            .aspectRatio(contentMode: .fit)
            .frame(minWidth: 300, idealWidth: min(image.size.width, 1400),
                   minHeight: 200, idealHeight: min(image.size.height, 900))
            .padding(12)
            .contentShape(Rectangle())
            .onTapGesture { dismiss() }
            .onExitCommand { dismiss() }
    }
}

/// A server-shared file (`ItemKind.file`): `files[0]` is a REFERENCE; the bytes come from
/// `core.fetchFile` into the core's cache. Inline images auto-fetch and preview.
struct SharedFileRow: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var row: RowModel

    var body: some View {
        if let file = row.item.files.first {
            if FileKind.isInlineImage(mime: file.mime, name: file.name, bytes: file.bytes) {
                InlineImageCard(rowId: row.id, file: file)
            } else {
                FileCard(rowId: row.id, file: file)
            }
        } else {
            Label(row.item.text.isEmpty ? "Shared file" : row.item.text, systemImage: "doc")
                .foregroundStyle(.secondary)
        }
    }
}

/// Phases: idle → downloading (progress) → saved (click opens) → failed (click retries).
struct FileCard: View {
    @EnvironmentObject private var bridge: CoreBridge
    let rowId: String
    let file: UploadedFile

    var body: some View {
        let transfer = bridge.fileTransfer(for: file)
        let kind = FileKind.kind(mime: file.mime, name: file.name)
        Button {
            switch transfer?.state {
            case "saved": bridge.openFile(path: transfer?.localPath ?? "")
            case "downloading": break
            default: bridge.fetchFile(rowId: rowId)
            }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: FileKind.symbol(kind: kind))
                    .font(.title2)
                    .foregroundStyle(.secondary)
                    .frame(width: 26)
                VStack(alignment: .leading, spacing: 2) {
                    Text(file.name.isEmpty ? "file" : file.name)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(statusLine(transfer, kind: kind))
                        .font(.caption)
                        .foregroundStyle(transfer?.state == "failed" ? .red : .secondary)
                    if transfer?.state == "downloading" {
                        ProgressView(value: progress(transfer))
                            .progressViewStyle(.linear)
                            .controlSize(.small)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(maxWidth: 340, alignment: .leading)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(helpText(transfer))
    }

    private func statusLine(_ transfer: FileTransfer?, kind: String) -> String {
        let subtitle = FileKind.subtitle(mime: file.mime, name: file.name, bytes: file.bytes)
        switch transfer?.state {
        case "downloading":
            let pct = Int((progress(transfer) * 100).rounded())
            return "downloading \(pct)%"
        case "saved": return "saved · open"
        case "failed":
            let message = transfer?.message ?? ""
            return message.isEmpty ? "failed · click to retry" : "failed: \(message)"
        default: return "\(subtitle) · download"
        }
    }

    private func helpText(_ transfer: FileTransfer?) -> String {
        switch transfer?.state {
        case "saved": return "Open the downloaded file"
        case "downloading": return "Downloading…"
        case "failed": return "Retry the download"
        default: return "Download this file from the server"
        }
    }
}

/// An inline image reference: fetched automatically when the row appears, previewed from
/// the core's cache file. Decoded bitmaps are not kept beyond the view.
struct InlineImageCard: View {
    @EnvironmentObject private var bridge: CoreBridge
    let rowId: String
    let file: UploadedFile
    @State private var viewing: NSImage?

    var body: some View {
        let transfer = bridge.fileTransfer(for: file)
        let image = transfer?.state == "saved" ? NSImage(contentsOfFile: transfer?.localPath ?? "") : nil
        VStack(alignment: .leading, spacing: 4) {
            ZStack {
                if let image {
                    Image(nsImage: image)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                        .onTapGesture { viewing = image }
                } else {
                    RoundedRectangle(cornerRadius: 6)
                        .fill(.quaternary.opacity(0.4))
                        .overlay {
                            if transfer?.state == "downloading" {
                                ProgressView(value: progress(transfer)).padding(30)
                            } else {
                                Image(systemName: "photo").font(.largeTitle).foregroundStyle(.tertiary)
                            }
                        }
                }
            }
            .frame(maxWidth: 320, maxHeight: 200)
            .clipShape(RoundedRectangle(cornerRadius: 6))
            Text(caption(transfer))
                .font(.caption)
                .foregroundStyle(transfer?.state == "failed" ? .red : .secondary)
                .onTapGesture {
                    if transfer?.state == "failed" { bridge.fetchFile(rowId: rowId) }
                }
        }
        .onAppear {
            // Auto-fetch once: re-fetching is free (the core dedupes by digest), but a
            // transfer already in any state must not be restarted by a scroll.
            if transfer == nil { bridge.fetchFile(rowId: rowId) }
        }
        .sheet(item: Binding(
            get: { viewing.map(IdentifiedImage.init) },
            set: { viewing = $0?.image }
        )) { item in
            ImageViewer(image: item.image)
        }
    }

    private func caption(_ transfer: FileTransfer?) -> String {
        switch transfer?.state {
        case "failed":
            let message = transfer?.message ?? ""
            return "\(file.name) · failed\(message.isEmpty ? "" : ": \(message)") · click to retry"
        case "downloading": return "\(file.name) · downloading"
        default: return file.name
        }
    }
}

private func progress(_ transfer: FileTransfer?) -> Double {
    guard let transfer, transfer.total > 0 else { return 0 }
    return min(1, Double(transfer.received) / Double(transfer.total))
}
