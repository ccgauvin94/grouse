import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The dev advisor's model (grouse#49), as a list-first picker rather than the
// provider/model text fields it replaces: pick a provider, then one of ITS models.
// The pin is SERVER config — GROUSE_ADVISOR_MODEL plus an optional
// GROUSE_ADVISOR_PROVIDER — so the same sheet serves two scopes:
//
//   peer == ""  this server (Settings → Dev), read/written through
//               Mgr.readGooseConfig/setGooseConfig/removeGooseConfig.
//   peer == "x" that roam endpoint's own config, through the label-addressed
//               config_read_for/upsert_for/remove_for — the pin belongs to the
//               box that will run the review, not to this client.
//
// "Server default" is a DELETE, not a value: an empty model id is a name no
// provider has, so clearing is its own row and the chat's own model is used.
Controls.Dialog {
    id: dialog
    title: dialog.peer.length > 0
           ? qsTr("Advisor model — %1").arg(dialog.peer)
           : qsTr("Advisor model")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(520, parent ? parent.width - 32 : 520)
    height: Math.min(620, parent ? parent.height - 32 : 620)

    /// The roam endpoint whose config holds the pin; empty is this server.
    property string peer: ""
    /// Whether that endpoint is connected RIGHT NOW. The pin is written to the box,
    /// so an offline endpoint cannot be read or written — say so instead of offering
    /// a Save that would silently do nothing (Android's sheet does the same).
    property bool endpointConnected: true

    // The main picker is main-wire-only. A Roam chat must not make its peer's
    // capabilities look like the main endpoint's; if the main wire is not the
    // current one, do not probe it from this sheet. For a peer, only a known
    // current peer can be ruled out in QML; unknown peers keep the C++ guard.
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: dialog.peer.length === 0
            && !roamSessionActive && gooseSupported
    readonly property bool peerUnsupported: {
        if (dialog.peer.length === 0) return !dialog.mainGooseSupported
        const prefix = "roam:" + dialog.peer + ":"
        return dialog.roamSessionActive && Mgr.currentSessionId.indexOf(prefix) === 0
                && !dialog.gooseSupported
    }
    readonly property bool endpointSupported: dialog.peer.length === 0
            ? dialog.mainGooseSupported : !dialog.peerUnsupported

    /// This endpoint's provider inventory: [{id, name, configured, hasCredentials,
    /// models:[...]}]. Filled by the host (Mgr.providerInventory or a peer answer).
    property var inventory: []
    /// True once an inventory answer has arrived (so an empty list is "nothing to
    /// choose from", not "still loading"). This server's inventory is already held by
    /// Manager, so only a peer's answer has to be waited for.
    property bool inventoryLoaded: false
    readonly property bool haveInventoryAnswer: dialog.peer.length === 0
                                                 || dialog.inventoryLoaded

    readonly property string modelKey: "GROUSE_ADVISOR_MODEL"
    readonly property string providerKey: "GROUSE_ADVISOR_PROVIDER"

    /// The saved pin as last read. Kept in local properties because a peer's map is
    /// not a bindable QML value (Mgr.peerConfigValue is an invokable).
    property string pinProvider: ""
    property string pinModel: ""
    /// What the user TAPPED. Distinct from the pin so a choice cannot be replaced
    /// by a derived default while the sheet is open.
    property string chosen: ""
    property bool typed: false
    property string typedProvider: ""
    property string typedModel: ""

    function refreshPin() {
        if (!dialog.endpointSupported) {
            dialog.pinProvider = ""
            dialog.pinModel = ""
            return
        }
        if (dialog.peer.length > 0) {
            dialog.pinProvider = Mgr.peerConfigValue(dialog.peer, dialog.providerKey);
            dialog.pinModel = Mgr.peerConfigValue(dialog.peer, dialog.modelKey);
        } else {
            const cfg = Mgr.serverConfig;
            dialog.pinProvider = cfg[dialog.providerKey] || "";
            dialog.pinModel = cfg[dialog.modelKey] || "";
        }
        if (!dialog.typed) {
            dialog.typedProvider = dialog.pinProvider;
            dialog.typedModel = dialog.pinModel;
            // PUSH, never bind: a `text:` binding dies on the first keystroke, and
            // reassigning the source here would fight the user. Assign the field.
            if (typedProviderField)
                typedProviderField.text = dialog.pinProvider;
            if (typedModelField)
                typedModelField.text = dialog.pinModel;
        }
    }

    function refreshInventory() {
        if (!dialog.endpointSupported) return
        if (dialog.peer.length > 0) {
            if (dialog.endpointConnected)
                Mgr.refreshPeerProviders(dialog.peer);
        } else {
            Mgr.refreshProviders();
            // Read the two keys by name (read-all would clear the shared config map,
            // blanking the Goose-config editor's rows for no reason here).
            Mgr.readGooseConfig(dialog.modelKey, false);
            Mgr.readGooseConfig(dialog.providerKey, false);
        }
    }

    /// The providers this picker may show. `configured` on an endpoint means "THIS
    /// box has the provider set up", so the app's setting applies unchanged. The
    /// user's own tap is added back, but the PIN is not: a pin whose provider is
    /// hidden must not reappear as if it were usable.
    function usableProviders() {
        const out = [];
        for (var i = 0; i < dialog.inventory.length; i++) {
            const p = dialog.inventory[i];
            const configured = p.configured && p.hasCredentials !== false;
            if (!Mgr.configuredProvidersOnly || configured || p.id === dialog.chosen)
                out.push(p);
        }
        return out;
    }
    readonly property string selected: {
        if (dialog.chosen.length > 0) return dialog.chosen;
        const usable = dialog.usableProviders();
        for (var i = 0; i < usable.length; i++)
            if (usable[i].id === dialog.pinProvider) return dialog.pinProvider;
        return usable.length > 0 ? usable[0].id : "";
    }
    function modelsFor(id) {
        for (var i = 0; i < dialog.inventory.length; i++)
            if (dialog.inventory[i].id === id)
                return dialog.inventory[i].models || [];
        return [];
    }
    function pinLabel() {
        if (dialog.pinModel.length === 0) return qsTr("Server default (this chat's own model)");
        return (dialog.pinProvider.length > 0 ? dialog.pinProvider + " · " : "") + dialog.pinModel;
    }
    function save(provider, model) {
        if (!dialog.endpointSupported) return
        if (dialog.peer.length > 0) {
            if (model.length === 0) Mgr.removePeerConfig(dialog.peer, dialog.modelKey, false);
            else Mgr.setPeerConfig(dialog.peer, dialog.modelKey, model, false);
            if (provider.length === 0) Mgr.removePeerConfig(dialog.peer, dialog.providerKey, false);
            else Mgr.setPeerConfig(dialog.peer, dialog.providerKey, provider, false);
            Mgr.readPeerConfig(dialog.peer, dialog.modelKey, false);
            Mgr.readPeerConfig(dialog.peer, dialog.providerKey, false);
        } else {
            if (model.length === 0) Mgr.removeGooseConfig(dialog.modelKey, false);
            else Mgr.setGooseConfig(dialog.modelKey, model, false);
            if (provider.length === 0) Mgr.removeGooseConfig(dialog.providerKey, false);
            else Mgr.setGooseConfig(dialog.providerKey, provider, false);
            Mgr.readGooseConfig(dialog.modelKey, false);
            Mgr.readGooseConfig(dialog.providerKey, false);
        }
        dialog.refreshPin();
    }
    function clearPin() {
        dialog.save("", "");
        dialog.close();
    }

    onOpened: {
        if (!dialog.endpointSupported) {
            dialog.close();
            return;
        }
        dialog.chosen = "";
        dialog.typed = false;
        dialog.refreshPin();
        dialog.refreshInventory();
    }

    Connections {
        target: Mgr
        function onPeerProvidersChanged() {
            if (dialog.visible && dialog.peer.length > 0)
                dialog.inventoryLoaded = true;
        }
        function onPeerConfigChanged() {
            if (dialog.visible && dialog.peer.length > 0)
                dialog.refreshPin();
        }
        function onServerConfigChanged() {
            if (dialog.visible && dialog.peer.length === 0)
                dialog.refreshPin();
        }
        function onProvidersChanged() {
            if (dialog.visible && dialog.peer.length === 0)
                dialog.inventoryLoaded = true;
        }
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            Layout.fillWidth: true
            text: dialog.pinLabel()
            font.weight: Font.DemiBold
            elide: Text.ElideRight
            color: dialog.pinModel.length > 0 ? Kirigami.Theme.textColor
                                              : Kirigami.Theme.disabledTextColor
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: dialog.peer.length > 0 && !dialog.endpointConnected
            text: qsTr("Connect to this endpoint to change its advisor model — the pin is written to the endpoint itself, not to this device.")
            color: Kirigami.Theme.disabledTextColor
            wrapMode: Text.Wrap
            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
        }

        // "Server default" is a DELETE (see the header) — its own row, not a blank
        // entry that would look like a model with no name.
        Controls.ItemDelegate {
            Layout.fillWidth: true
            text: qsTr("Server default")
            icon.name: "edit-clear"
            enabled: dialog.endpointConnected
                     && (dialog.pinModel.length > 0 || dialog.pinProvider.length > 0)
            onClicked: dialog.clearPin()
        }
        Kirigami.Separator { Layout.fillWidth: true }

        // Nothing usable: the inventory is still arriving, the endpoint's goose
        // predates providers/list, or the setting hides every provider it has set up.
        // Free text keeps the setting usable instead of a dead end.
        ColumnLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: dialog.haveInventoryAnswer && dialog.usableProviders().length === 0
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("No providers to choose from here — type one instead.")
                color: Kirigami.Theme.disabledTextColor
                wrapMode: Text.Wrap
                font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
            }
            Controls.TextField {
                id: typedProviderField
                Layout.fillWidth: true
                placeholderText: qsTr("Provider (optional)")
                onTextChanged: {
                    dialog.typed = true;
                    dialog.typedProvider = text;
                }
            }
            Controls.TextField {
                id: typedModelField
                Layout.fillWidth: true
                placeholderText: qsTr("Model")
                onTextChanged: {
                    dialog.typed = true;
                    dialog.typedModel = text;
                }
                onAccepted: if (text.trim().length > 0) {
                    dialog.save(typedProviderField.text.trim(), text.trim());
                    dialog.close();
                }
            }
            Controls.Button {
                text: qsTr("Save")
                enabled: dialog.endpointConnected && typedModelField.text.trim().length > 0
                onClicked: {
                    dialog.save(typedProviderField.text.trim(), typedModelField.text.trim());
                    dialog.close();
                }
            }
        }

        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: dialog.usableProviders().length > 0
            Repeater {
                model: dialog.usableProviders()
                delegate: Controls.Button {
                    text: (modelData.configured && modelData.hasCredentials !== false)
                          ? modelData.name
                          : qsTr("%1 (not set up)").arg(modelData.name)
                    checkable: true
                    checked: dialog.selected === modelData.id
                    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                    onClicked: dialog.chosen = modelData.id
                }
            }
        }

        ListView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.preferredHeight: Kirigami.Units.gridUnit * 14
            visible: dialog.usableProviders().length > 0
            clip: true
            model: dialog.modelsFor(dialog.selected)
            Controls.ScrollBar.vertical: Controls.ScrollBar { policy: Controls.ScrollBar.AsNeeded }
            delegate: Controls.ItemDelegate {
                width: ListView.view.width
                text: modelData
                icon.name: modelData === dialog.pinModel ? "checkmark" : ""
                onClicked: {
                    dialog.save(dialog.selected, modelData);
                    dialog.close();
                }
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: dialog.usableProviders().length > 0
                     && dialog.modelsFor(dialog.selected).length === 0
            text: qsTr("This provider lists no models.")
            color: Kirigami.Theme.disabledTextColor
            wrapMode: Text.Wrap
        }
    }
}
