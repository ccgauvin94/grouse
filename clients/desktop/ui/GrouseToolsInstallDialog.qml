import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Install the versioned server contract on the CONNECTED goose, not just on this laptop.
Controls.Dialog {
    id: dialog
    title: qsTr("Install grouse-tools")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(680, parent && parent.Window.window ? parent.Window.window.width * 0.9 : 680)
    height: Math.min(570, maxDialogHeight)

    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive && gooseSupported
    readonly property real maxDialogHeight: parent && parent.Window.window
        ? parent.Window.window.height * 0.9
        : 570
    readonly property string httpInstructions:
        "Streamable HTTP — one process for every session (recommended for a server)\n\n" +
        "1. From the Grouse checkout, build and run server/grouse-tools on the same podman network as goose:\n" +
        "   podman build -t localhost/grouse-tools:latest -f server/grouse-tools/Containerfile server/grouse-tools\n" +
        "   See server/grouse-tools/.env.example for attachments, ACP, assistant-state and push configuration.\n\n" +
        "2. Add ONE extension named grouse-tools to goose's config.yaml:\n" +
        "   extensions:\n" +
        "     grouse-tools:\n" +
        "       type: streamable_http\n" +
        "       uri: http://grouse-tools:8770/mcp\n" +
        "       enabled: true\n" +
        "       timeout: 300\n\n" +
        "3. Restart goose and open a NEW chat. Existing sessions keep their original extension list.\n" +
        "   The URL must be reachable from goose, not from this desktop."

    contentItem: Controls.ScrollView {
        contentWidth: availableWidth
        clip: true
        ColumnLayout {
            width: parent.width
            spacing: Kirigami.Units.smallSpacing

            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("One extension, one namespace: grouse-tools__*. Client and server share the Grouse release version and a separate contract version.")
            }
            Controls.Button {
                Layout.fillWidth: true
                text: qsTr("Install stdio on this Goose server")
                icon.name: "download"
                enabled: Mgr.online && dialog.mainGooseSupported
                onClicked: {
                    if (!dialog.mainGooseSupported) return
                    Mgr.installGrouseToolsStdio()
                    dialog.close()
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                color: Kirigami.Theme.disabledTextColor
                text: qsTr("Uses /usr/bin/env uvx on the connected server and pins this client's release tag. The server needs uvx on PATH and access to GitHub. One stdio child is spawned per session; use HTTP on a busy server. Open a NEW chat after installing.")
            }
            Kirigami.Separator { Layout.fillWidth: true }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Streamable HTTP instructions")
                font.bold: true
            }
            Controls.TextArea {
                id: httpArea
                Layout.fillWidth: true
                Layout.preferredHeight: 300
                readOnly: true
                wrapMode: TextEdit.Wrap
                font.family: "monospace"
                text: dialog.httpInstructions
            }
            Controls.Button {
                Layout.fillWidth: true
                text: qsTr("Copy HTTP instructions")
                icon.name: "edit-copy"
                onClicked: Mgr.copyToClipboard(dialog.httpInstructions)
            }
        }
    }
}
