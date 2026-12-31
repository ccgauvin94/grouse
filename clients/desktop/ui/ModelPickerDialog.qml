import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The list-first model picker (grouse#52), shared by the in-chat strip and the
// landing page. The stacked ComboBoxes it replaces showed one provider and one
// model at a time, so choosing a model meant knowing which provider carried it
// and opening two popups; this shows every provider as a chip and every model as
// a row, with the current pick checked.
//
// It is deliberately dumb about the wire: `providerChoices`/`modelChoices` are
// the SAME ConfigOption choices the old combos were bound to (already filtered by
// Manager's configured-providers rule), and a pick is a signal. Switching
// provider repopulates the model list asynchronously, so the dialog keeps the
// user's chosen provider separately from the applied one and says "Loading…"
// until the two agree — otherwise tapping a provider showed the PREVIOUS
// provider's models and a fast second tap picked the wrong one.
Controls.Dialog {
    id: dialog
    title: dialog.heading
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(520, parent ? parent.width - 32 : 520)
    height: Math.min(620, parent ? parent.height - 32 : 620)

    property string heading: qsTr("Model")

    // The choices themselves are ACP ConfigOptions and remain usable on plain
    // endpoints. Only the Goose provider/live-model catalog refresh is gated;
    // a Roam chat must not make its peer look like the main endpoint.
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive && gooseSupported

    /// ConfigOption choices: [{value, name}] for the provider, the model of the
    /// CURRENT provider, and extended-thinking effort (empty when unsupported).
    property var providerChoices: []
    property var modelChoices: []
    /// Extra model ids the provider reports live beyond the config option's catalog
    /// (Mgr.supportedModels, grouse#93). Empty on an older core.
    property var liveModels: []
    property var effortChoices: []
    /// Explicit ACP boolean options: [{id, name, currentValue}]. Select options
    /// stay on their existing provider/model/effort controls.
    property var booleanOptions: []
    property string currentProvider: ""
    property string currentModel: ""
    property string currentEffort: ""

    signal providerPicked(string value)
    signal modelPicked(string value)
    signal effortPicked(string value)
    signal booleanPicked(string id, string value)

    // What the user TAPPED in this sheet. Distinct from the applied value so a
    // choice cannot vanish under them while the server answers — the escape hatch
    // every picker here has (and the advisor picker's lesson, grouse#49).
    property string chosenProvider: ""
    property bool customOpen: false
    onOpened: {
        dialog.chosenProvider = "";
        dialog.customOpen = false;
        // `search` / `customField` are ids inside the dialog's contentItem, not
        // properties of the dialog object: `dialog.search` is undefined and threw
        // a TypeError on every open, leaving the previous search and custom model.
        search.text = "";
        customField.text = dialog.currentModel;
        // Refresh both halves of the catalog as the sheet opens: the provider
        // inventory and the active provider's live models (grouse#93).
        if (dialog.mainGooseSupported)
            Mgr.refreshModelCatalog();
    }

    /// Which provider's models to draw: the tapped one, else the applied one if it
    /// is in the list, else the first usable. Never a provider the picker hides.
    readonly property string selectedProvider: {
        if (dialog.chosenProvider.length > 0)
            return dialog.chosenProvider;
        for (var i = 0; i < dialog.providerChoices.length; i++)
            if (dialog.providerChoices[i].value === dialog.currentProvider)
                return dialog.currentProvider;
        // The applied provider is not in the filtered chip list (or the list is
        // empty): keep it as the selection so the model list drawn is ITS model
        // list. Falling back to the first chip left `modelsReady` false forever
        // — "Loading this provider's models…" with the models never shown.
        if (dialog.currentProvider.length > 0 || dialog.providerChoices.length === 0)
            return dialog.currentProvider;
        return dialog.providerChoices[0].value;
    }
    /// The model list in `modelChoices` belongs to the APPLIED provider; while a
    /// tap is in flight for another one there is nothing honest to draw.
    readonly property bool modelsReady: dialog.selectedProvider === dialog.currentProvider
                                        || dialog.providerChoices.length === 0
    /// Config-option model choices unioned with the live-fetched ids the catalog
    /// does not feature (same rule as Android's ModelSheet).
    readonly property var modelRows: {
        var out = [];
        var seen = {};
        var base = dialog.modelChoices || [];
        for (var i = 0; i < base.length; i++) {
            var b = base[i];
            var bv = b && b.value !== undefined ? b.value : b;
            if (bv === undefined || bv === null || String(bv).length === 0)
                continue;
            var key = String(bv);
            if (seen[key]) continue;
            seen[key] = true;
            out.push({
                value: key,
                name: b && b.name !== undefined && String(b.name).length > 0
                      ? String(b.name) : key
            });
        }
        var live = dialog.mainGooseSupported ? (dialog.liveModels || []) : [];
        for (var j = 0; j < live.length; j++) {
            var raw = live[j];
            var lv = raw && raw.value !== undefined ? raw.value : raw;
            if (lv === undefined || lv === null || String(lv).length === 0)
                continue;
            var lkey = String(lv);
            if (seen[lkey]) continue;
            seen[lkey] = true;
            out.push({
                value: lkey,
                name: raw && raw.name !== undefined && String(raw.name).length > 0
                      ? String(raw.name) : lkey
            });
        }
        return out;
    }

    function providerName(value) {
        for (var i = 0; i < dialog.providerChoices.length; i++)
            if (dialog.providerChoices[i].value === value)
                return dialog.providerChoices[i].name;
        return value;
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        // Current pick, so the sheet opens on an answer rather than a form.
        Controls.Label {
            Layout.fillWidth: true
            text: (dialog.currentProvider.length > 0
                   ? dialog.providerName(dialog.currentProvider) + " · " : "")
                  + (dialog.currentModel.length > 0 ? dialog.currentModel : qsTr("No model selected"))
            font.weight: Font.DemiBold
            elide: Text.ElideRight
        }

        Controls.TextField {
            id: search
            Layout.fillWidth: true
            placeholderText: qsTr("Search models…")
            // A model list can run to hundreds of rows; typing is faster than scrolling.
            // It never filters the PROVIDER chips: those are navigation, not matches.
        }

        Controls.Label {
            visible: dialog.providerChoices.length === 0
            Layout.fillWidth: true
            text: qsTr("No providers available here yet.")
            color: Kirigami.Theme.disabledTextColor
            wrapMode: Text.Wrap
        }

        // Provider chips: a row, wrapped, so more than a handful stay reachable.
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: dialog.providerChoices.length > 0
            Repeater {
                model: dialog.providerChoices
                delegate: Controls.Button {
                    text: modelData.name
                    checkable: true
                    checked: dialog.selectedProvider === modelData.value
                    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                    onClicked: {
                        // Tapping the applied provider is not a no-op: it is how a
                        // user who chose another one comes back to it.
                        dialog.chosenProvider = modelData.value;
                        if (modelData.value !== dialog.currentProvider)
                            dialog.providerPicked(modelData.value);
                    }
                }
            }
        }

        Controls.Label {
            visible: dialog.providerChoices.length > 0 && !dialog.modelsReady
            Layout.fillWidth: true
            text: qsTr("Loading this provider's models…")
            color: Kirigami.Theme.disabledTextColor
        }

        ListView {
            id: modelList
            objectName: "modelList"
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.preferredHeight: Kirigami.Units.gridUnit * 14
            visible: dialog.modelsReady && dialog.modelRows.length > 0
            clip: true
            Controls.ScrollBar.vertical: Controls.ScrollBar { policy: Controls.ScrollBar.AsNeeded }
            model: dialog.modelRows
            // The model list is flat and short enough that a delegate per row is
            // cheaper than a second filtered model: the search hides rows instead.
            delegate: Controls.ItemDelegate {
                id: modelRow
                // The vertical ScrollBar overlays the viewport: a row at full
                // view width puts the trailing checkmark underneath the bar
                // (grouse#116). Reserve the gutter, like the other lists.
                width: ListView.view.width - Kirigami.Units.gridUnit * 1.5
                readonly property string value: modelData.value
                readonly property string label: modelData.name
                readonly property bool current: value === dialog.currentModel
                visible: search.text.length === 0
                         || label.toLowerCase().indexOf(search.text.toLowerCase()) >= 0
                height: visible ? implicitHeight : 0
                contentItem: RowLayout {
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Label {
                        Layout.fillWidth: true
                        text: modelRow.label
                        elide: Text.ElideRight
                        font.weight: modelRow.current ? Font.DemiBold : Font.Normal
                    }
                    Kirigami.Icon {
                        visible: modelRow.current
                        source: "checkmark"
                        implicitWidth: 16
                        implicitHeight: 16
                        color: Kirigami.Theme.highlightColor
                    }
                }
                onClicked: {
                    dialog.modelPicked(modelRow.value);
                    dialog.close();
                }
            }
        }

        // Separate the effort control from the scrollable model list: without a
        // boundary the row reads as more list content (grouse#117). Gone when the
        // provider carries no thinking choices, so nothing extra appears then.
        Kirigami.Separator {
            objectName: "thinkingSeparator"
            Layout.fillWidth: true
            visible: dialog.effortChoices.length > 0
        }

        // Extended thinking sits with the model it applies to. A segmented row
        // rather than a combo: three or four values, one of them current.
        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: dialog.effortChoices.length > 0
            Controls.Label {
                text: qsTr("Thinking")
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
            }
            Repeater {
                model: dialog.effortChoices
                delegate: Controls.Button {
                    text: modelData.name
                    checkable: true
                    checked: dialog.currentEffort === modelData.value
                    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                    onClicked: dialog.effortPicked(modelData.value)
                }
            }
            Item { Layout.fillWidth: true }
        }

        // Boolean config options are independent of provider/model choices. Use
        // Binding rather than a plain checked: binding: a user toggle otherwise
        // destroys the binding and a later server correction never reaches the row.
        Kirigami.Separator {
            objectName: "booleanSeparator"
            Layout.fillWidth: true
            visible: dialog.booleanOptions.length > 0
        }
        Repeater {
            model: dialog.booleanOptions
            delegate: Controls.Switch {
                id: booleanRow
                objectName: "booleanOption"
                Layout.fillWidth: true
                readonly property string booleanOptionId: modelData.id
                readonly property string optionValue: modelData.currentValue
                text: modelData.name
                // Do not let the click itself toggle checked: that destroys
                // the server binding. Emit the requested next value and let
                // the next authoritative snapshot move the switch.
                checkable: false
                onClicked: dialog.booleanPicked(booleanRow.booleanOptionId,
                                                checked ? "false" : "true")
                Binding {
                    target: booleanRow
                    property: "checked"
                    value: booleanRow.optionValue === "true"
                    restoreMode: Binding.RestoreBindingOrValue
                }
            }
        }

        // Free text, because goose accepts a model id the picker does not list (a
        // provider's catalog can lag its API). Same idea as Android's custom row.
        Controls.ItemDelegate {
            Layout.fillWidth: true
            visible: !dialog.customOpen
            text: qsTr("Custom model…")
            icon.name: "document-edit"
            onClicked: {
                dialog.customOpen = true;
                customField.forceActiveFocus();
            }
        }
        RowLayout {
            Layout.fillWidth: true
            visible: dialog.customOpen
            Controls.TextField {
                id: customField
                Layout.fillWidth: true
                placeholderText: qsTr("Model id")
                text: dialog.currentModel
                onAccepted: if (text.trim().length > 0) {
                    dialog.modelPicked(text.trim());
                    dialog.close();
                }
            }
            Controls.Button {
                text: qsTr("Use")
                enabled: customField.text.trim().length > 0
                onClicked: {
                    dialog.modelPicked(customField.text.trim());
                    dialog.close();
                }
            }
        }
    }
}
