import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// One chat's artifacts shelf (gh#123): every file the transcript carries (user
// uploads and server-shared files) and every image, with kind/size and a quick
// fetch for files. A pure view over Mgr.artifacts() — the core reads the
// transcript, this dialog only shows it.
Controls.Dialog {
    id: dialog
    title: qsTr("Artifacts")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(520, parent ? parent.width - 32 : 520)
    height: Math.min(620, parent ? parent.height - 32 : 620)

    property var artifacts: []
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    function refresh() {
        dialog.artifacts = dialog.gooseSupported ? Mgr.artifacts() : []
    }
    onAboutToShow: refresh()

    function fmtBytes(n) {
        if (n >= 1048576) return (n / 1048576).toFixed(1) + " MB"
        if (n >= 1024) return Math.round(n / 1024) + " KB"
        return n + " B"
    }

    contentItem: Item {
        Controls.Label {
            anchors.centerIn: parent
            visible: dialog.artifacts.length === 0
            text: qsTr("No files or images in this chat yet.")
            opacity: 0.6
        }
        ListView {
            anchors.fill: parent
            visible: dialog.artifacts.length > 0
            clip: true
            model: dialog.artifacts
            spacing: Kirigami.Units.smallSpacing
            delegate: RowLayout {
                width: ListView.view.width
                spacing: Kirigami.Units.smallSpacing
                Image {
                    visible: modelData.kind === "image" && modelData.preview.length > 0
                    source: modelData.kind === "image" ? modelData.preview : ""
                    sourceSize.width: 40
                    sourceSize.height: 40
                    Layout.preferredWidth: visible ? 40 : 0
                    Layout.preferredHeight: 40
                    fillMode: Image.PreserveAspectFit
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Controls.Label {
                        text: modelData.name
                        elide: Text.ElideMiddle
                        Layout.fillWidth: true
                    }
                    Controls.Label {
                        text: modelData.kind + " · " + dialog.fmtBytes(modelData.bytes)
                        font: Kirigami.Theme.smallFont
                        opacity: 0.65
                    }
                }
                Controls.Button {
                    visible: dialog.gooseSupported && modelData.kind === "file"
                    enabled: dialog.gooseSupported
                    text: qsTr("Fetch")
                    onClicked: {
                        if (dialog.gooseSupported)
                            Mgr.fetchFile(Mgr.currentSessionId, modelData.path, modelData.name,
                                          modelData.mime, modelData.sha256)
                    }
                }
            }
        }
    }
}
