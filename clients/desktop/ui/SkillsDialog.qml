import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Browse and edit the server's skills (each carries its whole SKILL.md in
// `content`). Skills goose bundles are read-only (`writable` false); Save and
// Delete are disabled for them and the editor is locked.
Controls.Dialog {
    id: dialog
    title: qsTr("Skills")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    // Explicit size (like Recipes/Scheduler): sizing from contentItem implicit
    // sizes alone collapses this dialog to near-nothing on QQC2.
    width: Math.min(720, parent ? parent.width - 32 : 720)
    height: Math.min(600, parent ? parent.height - 32 : 600)

    property var selectedSkill: null
    property string origContent: ""
    property bool discardRequested: false
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive && gooseSupported

    readonly property bool dirty: !!dialog.selectedSkill && dialog.selectedSkill.writable
                                  && skillTextArea.text !== dialog.origContent

    onOpened: {
        if (!dialog.mainGooseSupported) {
            dialog.close()
            return
        }
        dialog.discardRequested = false
        Mgr.refreshSkills()
    }
    // Re-assign on every selection: once the user edits the TextArea the `text:`
    // binding is gone (a QQC2 control breaks it on input), so this must push the
    // newly selected skill's content explicitly.
    onSelectedSkillChanged: {
        dialog.origContent = dialog.selectedSkill ? dialog.selectedSkill.content : ""
        skillTextArea.text = dialog.origContent
    }
    onClosed: {
        if (dialog.dirty && !dialog.discardRequested)
            discardDialog.open()
    }

    contentItem: RowLayout {
        spacing: Kirigami.Units.smallSpacing
        implicitWidth: 700
        implicitHeight: 600

        ListView {
            id: skillsList
            Layout.preferredWidth: 220
            Layout.fillHeight: true
            clip: true
            spacing: 2
            model: Mgr.skills
            // An explicitly assigned bar is NOT positioned for you (the default one
            // is): unanchored it lands on the view's LEFT edge, over the first column.
            Controls.ScrollBar.vertical: Controls.ScrollBar {
                policy: Controls.ScrollBar.AsNeeded
                anchors.right: parent.right
            }

            delegate: Controls.ItemDelegate {
                id: sdel
                // Reserve the overlaying scrollbar's width: a row at the full view
                // width puts its trailing text underneath the bar (same fix as the
                // recipes list and the tools list).
                width: ListView.view.width - Kirigami.Units.gridUnit * 1.5
                height: Math.max(44, sdelCol.implicitHeight + Kirigami.Units.smallSpacing * 2)
                onClicked: {
                    skillsList.currentIndex = index
                    dialog.selectedSkill = modelData
                }
                contentItem: Column {
                    id: sdelCol
                    spacing: 1
                    Controls.Label {
                        text: modelData.name
                        textFormat: Text.PlainText
                        width: parent.width
                        elide: Text.ElideRight
                        font.bold: true
                    }
                    Controls.Label {
                        text: modelData.description
                        textFormat: Text.PlainText
                        width: parent.width
                        elide: Text.ElideRight
                        opacity: 0.7
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                        visible: text.length > 0
                    }
                }
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: Kirigami.Units.smallSpacing

            ColumnLayout {
                visible: !!dialog.selectedSkill
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Label {
                        text: dialog.selectedSkill ? dialog.selectedSkill.name : ""
                        font.bold: true
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                    }
                    Controls.Label {
                        text: dialog.selectedSkill
                              ? (dialog.selectedSkill.writable
                                 ? qsTr("Writable")
                                 : qsTr("Read-only (bundled)"))
                              : ""
                        opacity: 0.7
                    }
                }

                // Same class as the project/recipes editors: a bare TextArea
                // past the visible height is unreachable without a ScrollView
                // (a read-only bundled skill must still be readable).
                Controls.ScrollView {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    Controls.TextArea {
                        id: skillTextArea
                        wrapMode: Text.WrapAnywhere
                        readOnly: dialog.selectedSkill ? !dialog.selectedSkill.writable : true
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        text: qsTr("Save")
                        icon.name: "document-save"
                        enabled: dialog.mainGooseSupported && dialog.selectedSkill && dialog.selectedSkill.writable
                        onClicked: {
                            if (!dialog.mainGooseSupported) return
                            Mgr.saveSkill(dialog.selectedSkill.path,
                                          dialog.selectedSkill.name,
                                          dialog.selectedSkill.description,
                                          skillTextArea.text)
                            dialog.origContent = skillTextArea.text
                        }
                    }
                    Controls.Button {
                        text: qsTr("Delete")
                        icon.name: "edit-delete"
                        enabled: dialog.mainGooseSupported && dialog.selectedSkill && dialog.selectedSkill.writable
                        onClicked: {
                            if (!dialog.mainGooseSupported) return
                            deleteConfirm.targetPath = dialog.selectedSkill.path
                            deleteConfirm.targetName = dialog.selectedSkill.name
                            deleteConfirm.open()
                        }
                    }
                    Controls.Label {
                        text: dialog.selectedSkill
                              ? (dialog.selectedSkill.global ? qsTr("Global") : qsTr("Project"))
                              : ""
                        opacity: 0.6
                        Layout.fillWidth: true
                        horizontalAlignment: Text.AlignRight
                    }
                }
            }

            Controls.Label {
                visible: !dialog.selectedSkill
                text: qsTr("Select a skill to view it.")
                opacity: 0.7
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
                Layout.fillWidth: true
                Layout.fillHeight: true
            }
        }

        Controls.Dialog {
            id: deleteConfirm
            property string targetPath
            property string targetName
            title: qsTr("Delete skill")
            modal: true
            standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
            closePolicy: Controls.Popup.CloseOnEscape
            onAccepted: {
                if (!dialog.mainGooseSupported) return
                Mgr.deleteSkill(targetPath)
                dialog.selectedSkill = null
                skillsList.currentIndex = -1
            }
            contentItem: Controls.Label {
                wrapMode: Text.Wrap
                text: qsTr("Delete skill \"%1\"? This cannot be undone.").arg(deleteConfirm.targetName)
            }
        }

        Controls.Dialog {
            id: discardDialog
            title: qsTr("Discard changes?")
            modal: true
            standardButtons: Controls.Dialog.Discard | Controls.Dialog.Cancel
            closePolicy: Controls.Popup.CloseOnEscape
            onAccepted: {
                dialog.discardRequested = true
                dialog.close()
            }
            onRejected: dialog.open()
            contentItem: Controls.Label {
                wrapMode: Text.Wrap
                text: qsTr("Your edits to this skill have not been saved.")
            }
        }
    }
}
