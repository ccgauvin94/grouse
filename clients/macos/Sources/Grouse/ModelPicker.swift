import GrouseCore
import SwiftUI

// The provider / model / thinking-effort picker (docs/PARITY.md ui.model-picker), matching
// the desktop's ModelPickerDialog.qml:
//
// * Options come from `CoreListener.onConfig` (ids: provider, model, thinking_effort, mode).
//   An update can arrive with EMPTY choices (config_option_update); the last non-empty
//   choices are kept so a picker never blanks.
// * `setConfigOption` applies to the bound session (a pick is per chat); with none bound
//   the core queues it for the next one.
// * Provider choices are filtered to the providers the user configured (`providersList`
//   inventory: configured && hasCredentials, a missing hasCredentials counts as true). The
//   current value is always kept; a filter that leaves nothing shows everything; duplicate
//   labels with different values get "Label (value)".
// * A refused pick comes back as a status alert, never as a wire failure (CONTRACT §3.3).

final class ConfigStore: ObservableObject {
    @Published private(set) var options: [String: ConfigOption] = [:]
    /// Provider ids the user actually configured (from the unstable `providersList`).
    @Published private(set) var configuredProviders: [String] = []
    @Published var configuredOnly: Bool = UserDefaults.standard.object(forKey: "configuredProvidersOnly") as? Bool ?? true {
        didSet { UserDefaults.standard.set(configuredOnly, forKey: "configuredProvidersOnly") }
    }

    func apply(_ list: [ConfigOption]) {
        var next = options
        for option in list {
            var merged = option
            if let previous = options[option.id] {
                if merged.choices.isEmpty {
                    merged.choices = previous.choices
                }
                // Typed partial updates may omit kind or report unknown. Keep
                // metadata already learned, but accept a newly identified kind.
                if merged.kind.isEmpty || (merged.kind == "unknown" && previous.kind != "unknown") {
                    merged.kind = previous.kind
                }
            }
            next[option.id] = merged
        }
        options = next
        NSLog("grouse.config: options=%@", list.map { "\($0.id)=\($0.value)(\($0.choices.count))" }.joined(separator: " "))
    }

    func reset() {
        options = [:]
    }

    /// Raw JSON from goose: `[{providerId, providerName, configured, hasCredentials, models}]`.
    func applyProviders(json: String) {
        guard let data = json.data(using: .utf8),
              let array = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return }
        let configured = array.compactMap { entry -> String? in
            guard let id = entry["providerId"] as? String, !id.isEmpty,
                  entry["configured"] as? Bool == true else { return nil }
            let hasCredentials = entry["hasCredentials"] as? Bool ?? true
            return hasCredentials ? id : nil
        }
        // An empty parse must not empty the picker (an older server, a bad answer).
        if configured.isEmpty && !configuredProviders.isEmpty { return }
        configuredProviders = configured
        NSLog("grouse.config: configured providers=%@", configured.joined(separator: ","))
    }

    func value(_ id: String) -> String { options[id]?.value ?? "" }

    /// Display name of an option's current value.
    func currentName(_ id: String) -> String {
        guard let option = options[id] else { return "" }
        return option.choices.first { $0.value == option.value }?.name ?? option.value
    }

    func choices(_ id: String) -> [ConfigChoice] { options[id]?.choices ?? [] }

    var providerChoices: [ConfigChoice] {
        let all = choices("provider")
        let current = value("provider")
        var keep = all
        if configuredOnly && !configuredProviders.isEmpty {
            keep = all.filter { $0.value == current || configuredProviders.contains($0.value) }
            if keep.isEmpty { keep = all }
        }
        return disambiguated(keep)
    }

    var summary: String {
        let parts = [currentName("provider"), currentName("model"), currentName("thinking_effort")]
            .filter { !$0.isEmpty }
        return parts.isEmpty ? "Model" : parts.joined(separator: " · ")
    }

    private func disambiguated(_ choices: [ConfigChoice]) -> [ConfigChoice] {
        var seenExact = Set<String>()
        var seenLabel = Set<String>()
        var out: [ConfigChoice] = []
        for choice in choices {
            let exact = choice.name + "\n" + choice.value
            if seenExact.contains(exact) { continue }
            seenExact.insert(exact)
            var entry = choice
            if !choice.name.isEmpty, seenLabel.contains(choice.name), !choice.value.isEmpty {
                entry.name = "\(choice.name) (\(choice.value))"
            }
            seenLabel.insert(choice.name)
            out.append(entry)
        }
        return out
    }
}

/// Toolbar button: "Provider · model · effort", opening the picker sheet.
struct ModelPickerButton: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ConfigStore
    @State private var showing = false

    var body: some View {
        Button {
            showing = true
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "cpu")
                    .foregroundStyle(.secondary)
                Text(store.summary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.down")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(.secondary)
            }
        }
        .disabled(store.options["model"] == nil && store.options["provider"] == nil)
        .help("Choose the provider and model for this chat")
        .sheet(isPresented: $showing) {
            ModelPickerSheet(store: store) { id, value in
                bridge.setConfig(id: id, value: value)
            }
        }
    }
}

/// goose's permission mode (the `mode` option) — not grouse's dev mode.
struct PermissionModeMenu: View {
    @EnvironmentObject private var bridge: CoreBridge
    @ObservedObject var store: ConfigStore

    var body: some View {
        if let option = store.options["mode"], !option.choices.isEmpty {
            Menu {
                ForEach(option.choices, id: \.value) { choice in
                    Button {
                        bridge.setConfig(id: "mode", value: choice.value)
                    } label: {
                        if choice.value == option.value {
                            Label(choice.name, systemImage: "checkmark")
                        } else {
                            Text(choice.name)
                        }
                    }
                }
            } label: {
                Label(store.currentName("mode"), systemImage: "hand.raised")
            }
            .help("goose permission mode")
        }
    }
}

struct ModelPickerSheet: View {
    @ObservedObject var store: ConfigStore
    let onSet: (String, String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var search = ""
    @State private var chosenProvider = ""
    @State private var customModel = ""

    /// The model list belongs to the provider the core has APPLIED. Until the new provider's
    /// list arrives, the old one must not be pickable (a fast second click would pick a
    /// model from the previous provider).
    private var modelsReady: Bool {
        chosenProvider.isEmpty || chosenProvider == store.value("provider")
    }

    private var filteredModels: [ConfigChoice] {
        let all = store.choices("model")
        let needle = search.trimmingCharacters(in: .whitespaces).lowercased()
        guard !needle.isEmpty else { return all }
        return all.filter { $0.name.lowercased().contains(needle) || $0.value.lowercased().contains(needle) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Model for this chat").font(.headline)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            Text(store.summary).font(.caption).foregroundStyle(.secondary)

            if !store.providerChoices.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(store.providerChoices, id: \.value) { choice in
                            let selected = (chosenProvider.isEmpty ? store.value("provider") : chosenProvider) == choice.value
                            Button(choice.name.isEmpty ? choice.value : choice.name) {
                                chosenProvider = choice.value
                                if choice.value != store.value("provider") {
                                    onSet("provider", choice.value)
                                }
                            }
                            .buttonStyle(.bordered)
                            .tint(selected ? .accentColor : nil)
                        }
                    }
                }
                Toggle("Configured providers only", isOn: $store.configuredOnly)
                    .toggleStyle(.checkbox)
                    .font(.caption)
            }

            TextField("Search models…", text: $search)
                .textFieldStyle(.roundedBorder)

            Group {
                if modelsReady {
                    List(filteredModels, id: \.value) { choice in
                        Button {
                            onSet("model", choice.value)
                            dismiss()
                        } label: {
                            HStack {
                                Text(choice.name.isEmpty ? choice.value : choice.name)
                                Spacer()
                                if choice.value == store.value("model") {
                                    Image(systemName: "checkmark").foregroundStyle(.tint)
                                }
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    .listStyle(.bordered)
                } else {
                    VStack {
                        Spacer()
                        ProgressView()
                        Text("Loading this provider's models…").foregroundStyle(.secondary)
                        Spacer()
                    }
                    .frame(maxWidth: .infinity)
                }
            }
            .frame(minHeight: 260)

            if let effort = store.options["thinking_effort"], !effort.choices.isEmpty {
                Picker("Thinking", selection: Binding(
                    get: { effort.value },
                    set: { onSet("thinking_effort", $0) }
                )) {
                    ForEach(effort.choices, id: \.value) { choice in
                        Text(choice.name.isEmpty ? choice.value : choice.name).tag(choice.value)
                    }
                }
                .pickerStyle(.segmented)
            }

            // goose accepts model ids its catalog does not list.
            HStack {
                TextField("Custom model id…", text: $customModel)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(applyCustom)
                Button("Use", action: applyCustom)
                    .disabled(customModel.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 460, height: 560)
    }

    private func applyCustom() {
        let id = customModel.trimmingCharacters(in: .whitespaces)
        guard !id.isEmpty else { return }
        onSet("model", id)
        dismiss()
    }
}
