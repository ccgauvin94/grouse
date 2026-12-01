import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

Controls.Dialog {
    id: dialog
    title: qsTr("Connect to goosed")
    modal: true
    standardButtons: Controls.Dialog.Save | Controls.Dialog.Cancel
    closePolicy: Controls.Popup.CloseOnEscape

    // Edits stay LOCAL until Save. Pushing each keystroke to Mgr (the old behavior)
    // meant Cancel could not cancel: a half-typed host, a cleared secret key or a
    // stray digit in the port was already in QSettings, and the next connect dialed
    // it. The text fields are loaded once on open rather than bound (a two-way
    // `text:`/`onTextChanged` pair loops).
    onAccepted: commit()
    onRejected: reload()
    function commit() {
        Mgr.host = hostField.text
        Mgr.port = portField.text
        Mgr.secretKey = keyField.text
        Mgr.workingDir = cwdField.text
        Mgr.useTls = tlsBox.checked
    }
    Component.onCompleted: reload()
    function reload() {
        hostField.text = Mgr.host
        portField.text = Mgr.port
        keyField.text = Mgr.secretKey
        cwdField.text = Mgr.workingDir
        tlsBox.checked = Mgr.useTls
        dialog.testMessage = ""
        dialog.testing = false
    }

    property bool testOk: false
    property string testMessage: ""
    property bool testing: false

    Connections {
        target: Mgr
        function onConnectionTested(ok, message) {
            dialog.testing = false
            dialog.testOk = ok
            dialog.testMessage = message
        }
    }

    onOpened: reload()

    contentItem: Column {
        spacing: Kirigami.Units.smallSpacing
        width: 420

        Controls.Label { text: qsTr("Host / tailnet IP") }
        Controls.TextField {
            id: hostField
            width: parent.width
        }

        Controls.Label { text: qsTr("Port") }
        Controls.TextField {
            id: portField
            width: parent.width
            inputMethodHints: Qt.ImhDigitsOnly
        }

        Controls.CheckBox {
            id: tlsBox
            text: qsTr("Use TLS (wss)")
        }

        Controls.Label { text: qsTr("Secret key") }
        Controls.TextField {
            id: keyField
            width: parent.width
            echoMode: TextInput.Password
        }

        // Probe the endpoint before committing: reachability, TLS, secret key,
        // and the ACP handshake — reported here instead of a silent landing page.
        // Kept next to the credentials (not at the bottom, where short screens
        // clip the dialog's last row).
        Controls.Button {
            width: parent.width
            implicitHeight: Kirigami.Units.gridUnit * 2
            text: qsTr("Test connection")
            icon.name: "network-connect"
            onClicked: {
                // The probe drives a REAL connect, which reads Mgr's settings, so what
                // the user typed has to be committed first. Testing is an explicit
                // "use these" act; Cancel afterwards still restores the fields, and the
                // next Save is what keeps them.
                dialog.commit()
                dialog.testing = true
                dialog.testMessage = qsTr("Testing…")
                Mgr.testConnection()
            }
        }
        Controls.Label {
            width: parent.width
            visible: dialog.testMessage.length > 0
            text: dialog.testMessage
            color: dialog.testing ? Kirigami.Theme.textColor
                                  : (dialog.testOk ? Kirigami.Theme.positiveTextColor
                                                   : Kirigami.Theme.negativeTextColor)
            wrapMode: Text.Wrap
            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
        }

        Controls.Label { text: qsTr("Server working directory (for new chats)") }
        Controls.TextField {
            id: cwdField
            width: parent.width
            placeholderText: qsTr("e.g. /home/colin/Projects/Inbox")
        }
    }
}
