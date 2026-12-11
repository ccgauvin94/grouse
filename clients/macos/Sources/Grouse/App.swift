import SwiftUI
import GrouseCore

/// The app. One window, one connection, one chat on screen — the same shape as the KDE
/// client, because the core is the same and the surfaces map one-to-one.
@main
struct GrouseApp: App {
    @StateObject private var bridge = CoreBridge()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(bridge)
                .frame(minWidth: 760, minHeight: 480)
        }
        .commands {
            CommandGroup(after: .newItem) {
                Button("New Chat") { bridge.newChat() }
                    .keyboardShortcut("n", modifiers: .command)
                Button("New Dev Chat") { bridge.newChat(mode: "dev") }
                    .keyboardShortcut("n", modifiers: [.command, .shift])
                Divider()
                Button("Reload Session List") { bridge.listSessions() }
            }
            CommandMenu("Chat") {
                // ⌘. is the Mac's "stop"; the composer's button is the same action.
                Button("Stop") { bridge.cancel() }
                    .keyboardShortcut(".", modifiers: .command)
                    .disabled(!bridge.prompting)
                Divider()
                Button("Reload Chat") { bridge.reloadChat(full: false) }
                    .keyboardShortcut("r", modifiers: .command)
                    .disabled(bridge.currentSessionId.isEmpty)
                Button("Full Reload from Server") { bridge.reloadChat(full: true) }
                    .keyboardShortcut("r", modifiers: [.command, .shift])
                    .disabled(bridge.currentSessionId.isEmpty)
                Divider()
                Button("Compact Context") { bridge.compactContext() }
                    .disabled(bridge.currentSessionId.isEmpty)
                Button("Clear Context…") { bridge.confirmingClearContext = true }
                    .disabled(bridge.currentSessionId.isEmpty)
            }
            ChatTextSizeCommands()
        }

        Settings {
            SettingsView()
                .environmentObject(bridge)
        }
    }
}

struct RootView: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        if !bridge.connected {
            ConnectView()
                .task {
                    // Auto-connect (Settings), or the GROUSE_OPEN_SESSION debug hook (see
                    // CoreBridge.openLaunchSessionIfRequested): connect with saved settings.
                    let debugOpen = ProcessInfo.processInfo.environment["GROUSE_OPEN_SESSION"] != nil
                    if (bridge.autoConnect || debugOpen), !bridge.host.isEmpty, !bridge.secretKey.isEmpty,
                       !bridge.isConnecting {
                        bridge.connect()
                    }
                }
        } else {
            // The status bar is a sibling BELOW the split view, not a safeAreaInset on it:
            // on macOS an inset on a NavigationSplitView does not reliably reach the detail
            // column, so the chat's composer was drawn underneath the status bar.
            VStack(spacing: 0) {
                NavigationSplitView {
                    SidebarView()
                        .navigationSplitViewColumnWidth(min: 220, ideal: 260, max: 360)
                } detail: {
                    if bridge.currentSessionId.isEmpty {
                        EmptyChatView()
                    } else {
                        ChatView(chat: bridge.chat)
                    }
                }
                // ONE presented sheet over two QUEUES: a second request appends instead of
                // replacing the first, and answering by id reveals the next one. SwiftUI only
                // presents one sheet per hierarchy reliably, so the form queue follows the
                // approval queue rather than stacking a second `.sheet` modifier. Dismissing
                // without choosing denies/cancels every parked responder instead of stranding
                // a wire that is waiting for an answer.
                .sheet(isPresented: Binding(
                    get: { !bridge.permissionPrompts.isEmpty || !bridge.formPrompts.isEmpty },
                    set: { presented in
                        if !presented {
                            bridge.denyAllPermissions()
                            bridge.cancelAllForms()
                        }
                    }
                )) {
                    if let prompt = bridge.activePermission {
                        PermissionSheet(
                            prompt: prompt,
                            chatTitle: bridge.permissionSessionTitle(prompt.request),
                            owner: bridge.permissionOwner(prompt.request),
                            remaining: bridge.permissionPrompts.count
                        ) { id, optionId in
                            bridge.answerPermission(optionId, for: id)
                        }
                    } else if let form = bridge.activeForm {
                        ServerFormSheet(prompt: form) { action, values in
                            bridge.answerForm(form.id, action: action, values: values)
                        }
                    }
                }
                Divider()
                StatusBar()
            }
        }
    }
}

/// First run, and every later launch until a connection is made.
struct ConnectView: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        VStack(spacing: 16) {
            Text("Grouse").font(.largeTitle.weight(.semibold))
            Text("A native client for your own goose server.")
                .foregroundStyle(.secondary)

            Form {
                TextField("Host or tailnet IP", text: $bridge.host)
                TextField("Port", text: $bridge.port)
                SecureField("Secret key", text: $bridge.secretKey)
                Toggle("Use TLS (wss)", isOn: $bridge.useTls)
                TextField("Working directory on the server", text: $bridge.cwd)
            }
            .formStyle(.grouped)
            .frame(maxWidth: 460)

            Button { bridge.connect() } label: {
                if bridge.isConnecting {
                    ProgressView().controlSize(.small)
                } else {
                    Text("Connect")
                }
            }
            .keyboardShortcut(.defaultAction)
            .disabled(bridge.host.isEmpty || bridge.secretKey.isEmpty || bridge.isConnecting)

            if bridge.status != "disconnected" {
                Text(bridge.status).foregroundStyle(.secondary).font(.callout)
            }
            Text("The working directory must exist inside the goose container — `session/new` requires one.")
                .font(.caption)
                .foregroundStyle(.tertiary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 460)
        }
        .padding(40)
    }
}

struct EmptyChatView: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        ContentUnavailableView {
            Label("No chat open", systemImage: "message")
        } description: {
            Text("Pick a chat on the left, or start a new one.")
        } actions: {
            Button("New Chat") { bridge.newChat() }
                .keyboardShortcut(.defaultAction)
        }
    }
}

struct StatusBar: View {
    @EnvironmentObject private var bridge: CoreBridge

    var body: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(bridge.online ? Color.green : Color.secondary)
                .frame(width: 7, height: 7)
            Text(bridge.status).font(.caption).foregroundStyle(.secondary)
            Spacer()
            if bridge.contextSize > 0 {
                // The same reading the other clients put next to their donut; a real ring
                // is phase 2, the number is the honest part of it.
                Text("\(bridge.contextUsed)/\(bridge.contextSize) tokens")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            if bridge.replayProgress.total > 0 && !bridge.replayProgress.done {
                Text("loading \(bridge.replayProgress.loaded)/\(bridge.replayProgress.total)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 5)
        .background(.bar)
    }
}
