import SwiftUI
import GrouseCore

/// The chat's artifacts shelf (gh#123): every file and image its transcript carries,
/// one list, with Fetch for server-shared files. The CORE derives it from the rows
/// (`Core.artifacts(sessionId:)`), so it is a view over the chat, never a second store.
struct ArtifactsSheet: View {
    @EnvironmentObject private var bridge: CoreBridge
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let items = bridge.artifacts()
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Files and images").font(.headline)
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(14)
            Divider()
            if items.isEmpty {
                Text("No files or images in this chat yet.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(items.enumerated()), id: \.offset) { pair in
                            ArtifactRow(artifact: pair.element)
                            Divider()
                        }
                    }
                }
            }
        }
        .frame(width: 480, height: 380)
    }
}

private struct ArtifactRow: View {
    @EnvironmentObject private var bridge: CoreBridge
    let artifact: Artifact

    private var transfer: FileTransfer? { bridge.transfer(forPath: artifact.path) }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: artifact.kind == "image" ? "photo" : "doc")
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 2) {
                Text(artifact.name.isEmpty ? "file" : artifact.name).font(.callout)
                Text(subtitle).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if artifact.kind == "image" {
                Text("Image").font(.caption).foregroundStyle(.secondary)
            } else if let transfer, transfer.state == "saved", !transfer.localPath.isEmpty {
                Button("Open") { bridge.openFile(path: transfer.localPath) }
            } else if transfer?.state == "downloading" {
                ProgressView().controlSize(.small)
            } else if !artifact.path.isEmpty && !artifact.sha256.isEmpty {
                Button("Fetch") { bridge.fetchArtifact(artifact) }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    private var subtitle: String {
        var parts: [String] = []
        if !artifact.mime.isEmpty { parts.append(artifact.mime) }
        if artifact.bytes > 0 {
            parts.append(ByteCountFormatter.string(fromByteCount: Int64(clamping: artifact.bytes),
                                                   countStyle: .file))
        }
        return parts.isEmpty ? artifact.kind : parts.joined(separator: " · ")
    }
}
