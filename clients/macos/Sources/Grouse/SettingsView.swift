import AppKit
import SwiftUI

// The Settings window (⌘,). Daily-driver subset of the desktop's SettingsDialog.qml:
// connection (incl. TLS opt-out and a private CA), auto-connect, and the chat options
// that are pure client policy. Server-side settings (advisor model, goose config) are a
// later tier.
//
// Connection fields apply on Reconnect: a different server is a different core.

struct SettingsView: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        TabView {
            ConnectionSettings()
                .tabItem { Label("Connection", systemImage: "network") }
            ChatSettings(store: bridge.configStore)
                .tabItem { Label("Chat", systemImage: "bubble.left.and.bubble.right") }
            RoamSettings()
                .tabItem { Label("Roam", systemImage: "point.3.connected.trianglepath.dotted") }
        }
        .frame(width: 520)
        .padding(.vertical, 8)
    }
}

private struct ConnectionSettings: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        Form {
            Section {
                TextField("Host", text: $bridge.host, prompt: Text("goose.example.com or a tailnet IP"))
                TextField("Port", text: $bridge.port)
                SecureField("Secret key", text: $bridge.secretKey)
                TextField("Working directory", text: $bridge.cwd)
                    .help("Must exist inside the goose container — session/new requires one.")
            }
            Section("TLS") {
                Toggle("Use TLS (wss)", isOn: $bridge.useTls)
                Toggle("Accept invalid certificates", isOn: $bridge.acceptInvalidCerts)
                    .disabled(!bridge.useTls)
                if bridge.acceptInvalidCerts {
                    Text("Anyone on the network path can impersonate the server and read your secret key. Prefer a private CA below.")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
                HStack {
                    TextField("Private CA (PEM)", text: $bridge.caCertPath, prompt: Text("none — system roots only"))
                    Button("Choose…", action: chooseCaFile)
                    if !bridge.caCertPath.isEmpty {
                        Button("Clear") { bridge.caCertPath = "" }
                    }
                }
                .disabled(!bridge.useTls)
            }
            Section {
                Toggle("Connect automatically at launch", isOn: $bridge.autoConnect)
                HStack {
                    Text(bridge.status).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    Spacer()
                    if bridge.connected {
                        Button("Disconnect") { bridge.disconnect() }
                    }
                    Button(bridge.connected ? "Reconnect" : "Connect") { bridge.connect() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(bridge.host.isEmpty || bridge.secretKey.isEmpty || bridge.isConnecting)
                }
            }
        }
        .formStyle(.grouped)
    }

    private func chooseCaFile() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose the PEM file of the CA that signed your goose server's certificate"
        if panel.runModal() == .OK, let url = panel.url {
            bridge.caCertPath = url.path
        }
    }
}

private struct ChatSettings: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ConfigStore

    var body: some View {
        Form {
            Section("Text") {
                ChatTextSizeSetting()
            }
            Section("Model picker") {
                Toggle("Show configured providers only", isOn: $store.configuredOnly)
                Text("Hides providers goose has no credentials for. The current provider is always shown.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Advisor") {
                Toggle("Review each turn with the advisor", isOn: $bridge.advisorEnabled)
            }
        }
        .formStyle(.grouped)
    }
}

private struct ChatTextSizeSetting: View {
    @AppStorage(ChatTextSize.key) private var size = ChatTextSize.standard

    var body: some View {
        LabeledContent("Chat text size") {
            HStack(spacing: 10) {
                Text("A").font(.system(size: 11))
                Slider(value: $size, in: ChatTextSize.range, step: ChatTextSize.step)
                    .frame(width: 180)
                Text("A").font(.system(size: 18))
                Text("\(Int(size)) pt")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                    .frame(width: 40, alignment: .trailing)
                Button("Reset") { size = ChatTextSize.standard }
                    .disabled(size == ChatTextSize.standard)
            }
        }
        Text("Also in View ▸ Bigger Text (⌘=), Smaller Text (⌘-) and Actual Size (⌘0).")
            .font(.caption)
            .foregroundStyle(.secondary)
    }
}

private struct RoamSettings: View {
    @EnvironmentObject private var bridge: CoreBridge
    @State private var showAdd = false
    @State private var publicKey: String?

    var body: some View {
        Form {
            Section("This device") {
                DeviceCardBox()
                if let publicKey {
                    LabeledContent("Public key") {
                        Text(publicKey)
                            .font(.caption.monospaced())
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .textSelection(.enabled)
                    }
                }
            }
            Section("Peers") {
                if bridge.savedPeers.isEmpty {
                    Text("No saved peers.").foregroundStyle(.secondary)
                }
                ForEach(bridge.savedPeers.keys.sorted(), id: \.self) { label in
                    HStack {
                        Text(label)
                        Text(bridge.roamPeers.first { $0.label == label }?.status ?? "not dialed")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Spacer()
                        Button("Reconnect") { bridge.redialPeer(label: label) }
                            .disabled(!bridge.hasCore)
                        Button("Forget", role: .destructive) { bridge.forgetPeer(label: label) }
                    }
                }
                Button("Add Peer…") { showAdd = true }
                    .disabled(!bridge.hasCore)
                if !bridge.hasCore {
                    Text("Connect to the server first: the core that dials peers starts with it.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
        .sheet(isPresented: $showAdd) { PeerConnectSheet() }
        .onAppear { publicKey = RoamIdentity.publicKey() }
    }
}
