import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Shows and edits a project's instructions. Legacy mode edits the
// projects/<name>.md source through sources/update; project-memory mode uses
// the Grouse-owned project_instructions tools and fans the saved text out to
// associated chats. Opened by clicking a project header in the sidebar.
Controls.Dialog {
    id: dialog
    title: qsTr("Project")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    width: Math.min(560, parent ? parent.width - 32 : 560)
    height: Math.min(520, parent ? parent.height - 32 : 520)

    property string projectId
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive
            && (Mgr.endpointCapabilities === undefined
                || Mgr.endpointCapabilities.goose_support === true)
    property string origContent: ""
    property string memoryOrigContent: ""
    property bool discardRequested: false

    readonly property bool dirty: instructionsArea.text !== dialog.origContent
    readonly property bool memoryDirty: memoryArea.text !== dialog.memoryOrigContent

    onOpened: dialog.discardRequested = false
    onClosed: {
        if ((dialog.dirty || dialog.memoryDirty) && !dialog.discardRequested)
            discardDialog.open()
    }

    // A sources/list re-list (our own save, or another client's) lands here
    // while the dialog is open. Push it into the editor only while the user
    // hasn't dirtied it; the baseline always follows the server.
    Connections {
        target: Mgr
        function onProjectsChanged() {
            if (!dialog.visible || Mgr.projectMemoryEnabled) return
            const p = dialog.proj()
            if (!p) return
            const c = p.content || ""
            if (instructionsArea.text === dialog.origContent)
                instructionsArea.text = c
            dialog.origContent = c
        }
        function onProjectInstructionsChanged() {
            if (!dialog.visible) return
            const content = Mgr.projectInstructions[dialog.projectId] || ""
            // A save answers with the text already in the editor. Advance the
            // baseline then; a different concurrent update must not overwrite a draft.
            if (instructionsArea.text !== dialog.origContent
                    && instructionsArea.text !== content) return
            instructionsArea.text = content
            dialog.origContent = content
        }
        function onProjectMemoryChanged() {
            if (!dialog.visible) return
            const key = dialog.projectId + "/notes"
            const content = Mgr.projectMemory[key] || ""
            if (memoryArea.text !== dialog.memoryOrigContent
                    && memoryArea.text !== content) return
            memoryArea.text = content
            dialog.memoryOrigContent = content
        }
    }

    function openFor(id, name) {
        // Project sources are main-wire Goose APIs, not peer capabilities.
        if (!dialog.mainGooseSupported) return
        dialog.projectId = id
        dialog.title = name
        // Push, never bind: the TextArea's text: binding is gone once the
        // user types, so a reopened dialog must re-assign explicitly
        // (the SkillsDialog lesson).
        const p = dialog.proj()
        if (Mgr.projectMemoryEnabled) {
            dialog.origContent = Mgr.projectInstructions[id] || ""
            instructionsArea.text = dialog.origContent
            dialog.memoryOrigContent = Mgr.projectMemory[id + "/notes"] || ""
            memoryArea.text = dialog.memoryOrigContent
            Mgr.readProjectInstructionsForEditor(id)
            Mgr.readProjectMemoryForEditor(id, "notes")
        } else {
            dialog.origContent = p ? (p.content || "") : ""
            instructionsArea.text = dialog.origContent
            dialog.memoryOrigContent = ""
            memoryArea.text = ""
        }
        dialog.open()
    }
    function proj() {
        for (var i = 0; i < Mgr.projects.length; i++)
            if (Mgr.projects[i].id === dialog.projectId)
                return Mgr.projects[i]
        return null
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            text: qsTr("Instructions")
            font.weight: Font.DemiBold
        }
        // A bare TextArea has no flickable — long instructions were
        // unreachable past the box. ScrollView gives it one (the Recipes
        // prompt/instructions fix, same class).
        Controls.ScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Controls.TextArea {
                id: instructionsArea
                readOnly: !Mgr.projectMemoryEnabled && (dialog.proj() ? !dialog.proj().writable : true)
                wrapMode: Text.WrapAnywhere
                placeholderText: qsTr("(no instructions written yet)")
            }
        }
        Controls.Label {
            text: qsTr("These notes are given to every chat filed under this project.")
            color: Kirigami.Theme.disabledTextColor
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        Controls.Label {
            text: qsTr("Memory")
            font.weight: Font.DemiBold
            visible: Mgr.projectMemoryEnabled
        }
        Controls.ScrollView {
            visible: Mgr.projectMemoryEnabled
            Layout.fillWidth: true
            Layout.preferredHeight: 120
            Controls.TextArea {
                id: memoryArea
                wrapMode: Text.WrapAnywhere
                placeholderText: qsTr("(no project memory yet)")
            }
        }
        Controls.Button {
            text: qsTr("Save memory")
            visible: Mgr.projectMemoryEnabled
            enabled: dialog.memoryDirty
            onClicked: Mgr.updateProjectMemoryForEditor(dialog.projectId, "notes", memoryArea.text)
        }
        Controls.Label {
            text: Mgr.projectToolError
            visible: Mgr.projectToolError.length > 0
            color: Kirigami.Theme.negativeTextColor
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.Label {
                text: dialog.proj() && dialog.proj().root
                      ? qsTr("Root: ") + dialog.proj().root : ""
                textFormat: Text.PlainText
                color: Kirigami.Theme.disabledTextColor
                visible: text.length > 0
                elide: Text.ElideMiddle
                Layout.fillWidth: true
            }
            Controls.Label {
                text: dialog.proj() && !dialog.proj().writable ? qsTr("Read-only") : ""
                color: Kirigami.Theme.disabledTextColor
                visible: text.length > 0
            }
            Controls.Button {
                text: qsTr("Save")
                icon.name: "document-save"
                enabled: Mgr.projectMemoryEnabled
                         ? dialog.projectId.length > 0 && dialog.dirty
                         : dialog.proj() && dialog.proj().writable && dialog.dirty
                onClicked: {
                    if (Mgr.projectMemoryEnabled) {
                        Mgr.updateProjectInstructions(dialog.projectId, instructionsArea.text)
                        return
                    }
                    const p = dialog.proj()
                    if (!p) return
                    Mgr.saveProject(p.path, p.name, p.description || "", instructionsArea.text)
                    dialog.origContent = instructionsArea.text
                }
            }
        }
        Controls.Label {
            text: dialog.proj() && dialog.proj().description
                  ? qsTr("Description: ") + dialog.proj().description : ""
            textFormat: Text.PlainText
            color: Kirigami.Theme.disabledTextColor
            visible: text.length > 0
            wrapMode: Text.Wrap
            Layout.fillWidth: true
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
                text: qsTr("Your edits to this project have not been saved.")
            }
        }
    }
}
