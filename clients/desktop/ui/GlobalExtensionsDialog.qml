import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Global (config.yaml) extension controls — the defaults applied to NEW sessions,
// mirroring the Android client's Extensions screen. Per-extension enable switches
// plus per-tool allowlists for mcp-backed extensions. Changes take effect for new
// chats (existing sessions keep their own profiles).
Controls.Dialog {
    id: dialog
    title: qsTr("Tools")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    // QQuickDialog's implicitHeight already carries the header/footer; cap the
    // whole dialog to 90% of the window so Close stays reachable at the 760x480 minimum.
    width: Math.min(520, parent && parent.Window.window ? parent.Window.window.width * 0.9 : 520)
    height: Math.min(560, maxDialogHeight)

    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive && gooseSupported
    readonly property real maxDialogHeight: parent && parent.Window.window
        ? parent.Window.window.height * 0.9
        : 560
    readonly property real dialogChrome: (header ? header.implicitHeight : 0)
                                         + (footer ? footer.implicitHeight : 0)
                                         + topPadding + bottomPadding
                                         + Kirigami.Units.gridUnit
    readonly property real maxFormHeight: Math.max(Kirigami.Units.gridUnit * 10,
                                                   maxDialogHeight - dialogChrome)

    onOpened: {
        if (!dialog.mainGooseSupported) {
            dialog.close()
            return
        }
        Mgr.refreshGlobalExtensions()
    }

    contentItem: Controls.ScrollView {
        implicitHeight: Math.min(560, dialog.maxFormHeight)
        Layout.preferredHeight: implicitHeight
        contentWidth: availableWidth

        ColumnLayout {
            id: extensionsColumn
            width: parent.width
            spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            text: qsTr("Globally enabled extensions — applied to new chats")
            opacity: 0.7
            Layout.fillWidth: true
        }

        ListView {
            id: extList
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            spacing: 2
            model: Mgr.globalExtensions
            Controls.ScrollBar.vertical: Controls.ScrollBar {
                policy: Controls.ScrollBar.AsNeeded
                anchors.right: parent.right
            }

            delegate: Column {
                id: edel
                // The vertical ScrollBar overlays the viewport, so a row laid out to
                // the full view width puts its trailing type tag ("mcp", "platform",
                // "built in") underneath the bar and it reads as clipped. Reserve the
                // bar's width, the same way the chat bubbles do.
                width: ListView.view.width - Kirigami.Units.gridUnit * 1.5
                spacing: 2
                property bool expanded: false
                readonly property string eName: modelData.name
                // Toggles are keyed by configKey, not display name ("Extension Manager"
                // is keyed extensionmanager; see Manager::ExtDef).
                readonly property string eKey: modelData.key
                readonly property bool eAttrib: modelData.attrib
                readonly property bool eEnabled: modelData.enabled
                // Expander only where sub-tools actually exist (the saved allowlist or a
                // discovered catalogue filled modelData.tools — see Manager::globalExtensions).
                readonly property bool eHasTools: modelData.tools.length > 0

                RowLayout {
                    width: parent.width
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        flat: true
                        display: Controls.AbstractButton.IconOnly
                        icon.name: edel.expanded ? "arrow-down" : "arrow-right"
                        implicitWidth: Kirigami.Units.gridUnit
                        Layout.preferredWidth: Kirigami.Units.gridUnit
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 1.25
                        // Same fixed-slot trick as the chat tools drawer: the
                        // BUTTON hides, the column stays, so switches line up
                        // across rows with and without expanders.
                        opacity: edel.eHasTools ? 1.0 : 0.0
                        enabled: edel.eHasTools
                        onClicked: edel.expanded = !edel.expanded
                    }
                    Controls.Switch {
                        id: extensionSwitch
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 2.5
                        enabled: dialog.mainGooseSupported
                        onToggled: if (dialog.mainGooseSupported)
                            Mgr.setGlobalExtensionEnabled(edel.eKey, checked)
                    }
                    Binding {
                        target: extensionSwitch
                        property: "checked"
                        value: edel.eEnabled
                        restoreMode: Binding.RestoreBindingOrValue
                    }
                    Controls.Label {
                        text: edel.eName
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                        font.bold: true
                    }
                    Controls.Label {
                        text: modelData.type
                        textFormat: Text.PlainText
                        opacity: 0.6
                    }
                }

                Column {
                    width: parent.width
                    visible: edel.expanded
                    Repeater {
                        model: edel.eHasTools ? modelData.tools : []
                        delegate: RowLayout {
                            width: parent.width
                            spacing: Kirigami.Units.smallSpacing
                            Controls.Switch {
                                id: toolSwitch
                                Layout.preferredWidth: Kirigami.Units.gridUnit * 2.5
                                enabled: dialog.mainGooseSupported && edel.eEnabled
                                onToggled: if (dialog.mainGooseSupported)
                                    Mgr.setGlobalToolEnabled(edel.eKey, modelData.name, checked)
                            }
                            Binding {
                                target: toolSwitch
                                property: "checked"
                                value: modelData.on
                                restoreMode: Binding.RestoreBindingOrValue
                            }
                            Controls.Label {
                                text: modelData.name
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                            }
                        }
                    }
                    Controls.Label {
                        visible: edel.eAttrib && modelData.tools.length === 0
                        text: qsTr("Tool list is empty — open the tools panel in a chat to build it")
                        opacity: 0.6
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                    }
                }
            }
            }
        }
    }
}
