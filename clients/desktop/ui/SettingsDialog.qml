import QtQuick
import QtQuick.Controls
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// KDE-native settings dialog: fields in a Kirigami.FormLayout, persisted via
// QSettings through Mgr (which owns the QSettings store). Global tools live
// one level deeper — reached from here, not from the sidebar.
Controls.Dialog {
    id: dialog
    title: qsTr("Settings")
    modal: true
    standardButtons: Controls.Dialog.Close
    closePolicy: Controls.Popup.CloseOnEscape
    // QQC2 Dialog does not infer a usable width from the embedded FormLayout/
    // ScrollView; the form's own implicit size is exposed here and then bounded
    // by the window. This keeps long labels readable on a 4K screen without
    // letting the dialog outgrow a laptop display.
    implicitWidth: Math.min(Kirigami.Units.gridUnit * 42,
                            Math.max(Kirigami.Units.gridUnit * 30,
                                     contentItem.implicitWidth + leftPadding + rightPadding))
    // NOT overridden. QQuickDialog's own implicitHeight is contentItem + header +
    // footer + paddings, and it is right: the Close button box needs its own room.
    // The old override was computed from the form alone, which left the footer out —
    // the box then drew on top of the last rows and the scrollbar ran to the very
    // bottom edge, under it (reported 2026-11-30 with a screenshot). The window is
    // the only cap, applied below and handed back to the form through maxFormHeight.
    width: Math.min(implicitWidth,
                    parent && parent.Window.window
                        ? parent.Window.window.width * 0.9
                        : implicitWidth)
    height: Math.min(implicitHeight, maxDialogHeight)

    signal openGlobalTools()
    signal openTurnLog()
    signal openGooseConfig()
    signal openGrouseToolsInstall()

    // Settings and the advisor pin belong to the main Goose endpoint, not to
    // whichever Roam chat happens to be on screen. If that endpoint cannot be
    // identified, stay safe rather than reading its config through the peer.
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true
    readonly property bool roamSessionActive: typeof Mgr.onRoamSession === "function"
            && Mgr.onRoamSession()
    readonly property bool mainGooseSupported: !roamSessionActive && gooseSupported

    Component.onCompleted: reload()
    function reload() {
        hostField.text = Mgr.host
        portField.text = Mgr.port
        tlsBox.checked = Mgr.useTls
        insecureTlsBox.checked = Mgr.acceptInvalidCerts
        caCertField.text = Mgr.caCertPath
        keyField.text = Mgr.secretKey
        cwdField.text = Mgr.workingDir
        autoBox.checked = Mgr.autoConnectEnabled
        notifyBox.checked = Mgr.notificationsEnabled
        configuredOnlyBox.checked = Mgr.configuredProvidersOnly
        pushBox.checked = Push.enabled
        roamBox.checked = Mgr.roamEnabled
        runSummariesBox.checked = Mgr.runSummaries
        rescaleBox.checked = Mgr.rescaleImages
        debugBox.checked = Mgr.debugTools
        featuresBox.checked = Mgr.features
        grouseToolsBox.checked = Mgr.grouseTools
        projectsBox.checked = Mgr.projectMemoryEnabled
        assistantStackBox.checked = Mgr.assistantStack
        advisorBox.checked = Mgr.advisor
        // The advisor's model lives on the server, so the row below is only
        // truthful if these two keys are read every time the dialog opens.
        refreshAdvisorConfig()
        dialog.testMessage = ""
    }
    onOpened: reload()

    // Persist everything up front so closing is always safe.
    function commit() {
        Mgr.host = hostField.text
        Mgr.port = portField.text
        Mgr.useTls = tlsBox.checked
        Mgr.acceptInvalidCerts = insecureTlsBox.checked
        Mgr.caCertPath = caCertField.text.trim()
        Mgr.secretKey = keyField.text
        Mgr.workingDir = cwdField.text
        Mgr.autoConnectEnabled = autoBox.checked
        Mgr.notificationsEnabled = notifyBox.checked
        Mgr.configuredProvidersOnly = configuredOnlyBox.checked
        Mgr.roamEnabled = roamBox.checked
        Mgr.rescaleImages = rescaleBox.checked
        Mgr.debugTools = debugBox.checked
        if (dialog.mainGooseSupported) {
            Mgr.runSummaries = runSummariesBox.checked
            Mgr.features = featuresBox.checked
            Mgr.grouseTools = grouseToolsBox.checked
            Mgr.projectMemoryEnabled = projectsBox.checked
            Mgr.assistantStack = assistantStackBox.checked
            Mgr.advisor = advisorBox.checked
        }
    }
    onClosed: commit()

    // --- advisor model (gh#49, server half) ------------------------------------
    // The advisor's model is SERVER config, not a QSettings value: two config.yaml
    // keys, GROUSE_ADVISOR_MODEL and the optional GROUSE_ADVISOR_PROVIDER. Unset
    // means "the chat's own model", and that is spelled as an ABSENT key — an
    // empty string is a different value, so absence is what the row reads.
    // Both keys are non-secret, so a plain read is enough and the shared config
    // map (`Mgr.gooseConfig`, NOTIFY serverConfigChanged) carries them.
    readonly property string advisorModelValue: {
        if (!dialog.mainGooseSupported) return ""
        const rows = Mgr.gooseConfig
        for (let i = 0; i < rows.length; ++i)
            if (rows[i].key === "GROUSE_ADVISOR_MODEL") return rows[i].value
        return ""
    }
    readonly property string advisorProviderValue: {
        if (!dialog.mainGooseSupported) return ""
        const rows = Mgr.gooseConfig
        for (let i = 0; i < rows.length; ++i)
            if (rows[i].key === "GROUSE_ADVISOR_PROVIDER") return rows[i].value
        return ""
    }
    readonly property bool advisorModelSet: advisorModelValue.length > 0
    // A provider is optional, so only show the separator when there is one on
    // both sides of it.
    readonly property string advisorDisplay: !advisorModelSet
        ? qsTr("Chat's model")
        : (advisorProviderValue.length > 0
           ? advisorProviderValue + " · " + advisorModelValue
           : advisorModelValue)

    function refreshAdvisorConfig() {
        if (!dialog.mainGooseSupported) return
        // By name, not read-all: refreshGooseConfig() clears the shared map first,
        // which would blank the Goose config editor's rows for no reason here.
        Mgr.readGooseConfig("GROUSE_ADVISOR_MODEL", false)
        Mgr.readGooseConfig("GROUSE_ADVISOR_PROVIDER", false)
    }

    function openAdvisorEditor() {
        if (dialog.mainGooseSupported)
            advisorModelDialog.open()
    }

    function clearAdvisor() {
        if (!dialog.mainGooseSupported) return
        // DELETE both keys — "server default" is the absence of the keys, and only
        // a delete makes the advisor fall back to the chat's own model.
        Mgr.removeGooseConfig("GROUSE_ADVISOR_MODEL", false)
        Mgr.removeGooseConfig("GROUSE_ADVISOR_PROVIDER", false)
        refreshAdvisorConfig()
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

    // The form outgrew the screen once Dev landed: a Dialog sizes itself to its
    // content, so the last sections (Features, Dev, and the Disconnect/Global tools
    // row) were below the window edge with no way to reach them. Scrolling the form
    // and capping the visible height is the whole fix — the dialog stays centred and
    // the sections below the fold are a scroll away instead of unreachable.
    //
    // 80% of the window, not a fixed pixel height: the same dialog has to fit a 13"
    // laptop and a 4K monitor, and a fixed cap is wrong on one of them.
    // A Dialog is a Popup, not an Item, so `Window.window` is not available here —
    // Qt warns ("Window.window does only support types deriving from Item") and the
    // cap fell through to the fixed fallback on every screen. The attached property
    // belongs on the popup's parent item, which is the window's contentItem.
    readonly property real maxDialogHeight: parent && parent.Window.window
        ? parent.Window.window.height * 0.9
        : Kirigami.Units.gridUnit * 44
    // What the dialog spends on itself: the title header, the Close box, the padding,
    // and one gutter so a full form never touches the footer.
    readonly property real dialogChrome: (header ? header.implicitHeight : 0)
                                         + (footer ? footer.implicitHeight : 0)
                                         + topPadding + bottomPadding
                                         + Kirigami.Units.gridUnit
    readonly property real maxFormHeight: Math.max(Kirigami.Units.gridUnit * 10,
                                                   maxDialogHeight - dialogChrome)

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing
        // The form reports its own natural width; the dialog adds padding and
        // clamps it. The old literal 520 clipped newly added long labels.
        implicitWidth: form.implicitWidth + Kirigami.Units.gridUnit * 2

        Controls.ScrollView {
            id: scroll
            Layout.fillWidth: true
            // No rightPadding: the form below reserves the scrollbar's gutter itself
            // from the ScrollView's real width (availableWidth did not track it, so
            // wrapped descriptions ran under the bar and were clipped mid-sentence).
            // The form's own height until it exceeds the cap; then the cap, and the
            // ScrollView takes over.
            Layout.preferredHeight: Math.min(form.implicitHeight, dialog.maxFormHeight)
            // No horizontal scrolling: the form fills the width it is given.
            contentWidth: availableWidth
            clip: true
            Controls.ScrollBar.vertical.policy: form.implicitHeight > height
                ? Controls.ScrollBar.AsNeeded : Controls.ScrollBar.AlwaysOff

            Kirigami.FormLayout {
                id: form
                // A vertical ScrollBar overlays the viewport, so availableWidth does not
                // shrink for it: a full-width form put every field's right edge under the
                // bar. One gridUnit is the gutter (RecipesDialog's reserve, minus the
                // quarter it does not need).
                // A real width, not Layout.fillWidth (the ScrollView is not a Layout):
                // two gridUnits keep the wrapped text clear of the overlay scrollbar.
                width: Math.max(0, scroll.width - Kirigami.Units.gridUnit * 2)
                Layout.topMargin: Kirigami.Units.smallSpacing

                // THE BOUNDARY (docs/NON_STANDARD.md): every feature this client adds that
                // stock goose does not have. Off is a plain goose client — the CORE refuses
                // the extra calls and the entry points disappear, so a server that is just
                // `goose serve` is never asked for anything it cannot answer.
                Controls.Label {
                    visible: dialog.mainGooseSupported
                    text: qsTr("Grouse features")
                    font.bold: true
                    Kirigami.FormData.label: ""
                }
                Controls.CheckBox {
                    id: featuresBox
                    visible: dialog.mainGooseSupported
                    text: qsTr("Enable everything grouse adds")
                    Kirigami.FormData.label: qsTr("Boundary:")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    color: Kirigami.Theme.disabledTextColor
                    Kirigami.FormData.label: ""
                    visible: dialog.mainGooseSupported
                    text: qsTr("Off: no My Day, threads, advisor, run labels or notifications. Chat, recipes, tools, projects and config still work.")
                }
                Controls.CheckBox {
                    id: grouseToolsBox
                    visible: dialog.mainGooseSupported
                    enabled: featuresBox.checked
                    text: qsTr("Grouse tools (files, push, My Day)")
                    Kirigami.FormData.label: qsTr("Sub-feature:")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    color: Kirigami.Theme.disabledTextColor
                    Kirigami.FormData.label: ""
                    visible: dialog.mainGooseSupported
                    text: qsTr("The versioned grouse-tools MCP contract. Off refuses file transfer and Grouse tool calls, unregisters push, and hides My Day. Attachments are never silently dropped.")
                }
                Controls.Button {
                    visible: dialog.mainGooseSupported
                    text: qsTr("Install grouse-tools…")
                    icon.name: "download"
                    Kirigami.FormData.label: ""
                    onClicked: { dialog.commit(); dialog.close(); dialog.openGrouseToolsInstall() }
                }
                Controls.CheckBox {
                    id: projectsBox
                    visible: dialog.mainGooseSupported
                    enabled: featuresBox.checked && grouseToolsBox.checked
                    text: qsTr("Project memory and instructions")
                    Kirigami.FormData.label: qsTr("Sub-feature:")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    color: Kirigami.Theme.disabledTextColor
                    Kirigami.FormData.label: ""
                    visible: dialog.mainGooseSupported
                    text: qsTr("Project-scoped memory and versioned instructions, independent of working directories. Off preserves legacy Goose projects.")
                }
                Controls.CheckBox {
                    id: assistantStackBox
                    visible: dialog.mainGooseSupported
                    enabled: featuresBox.checked && grouseToolsBox.checked
                    text: qsTr("Assistant stack (My Day and threads)")
                    Kirigami.FormData.label: qsTr("Sub-feature:")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    color: Kirigami.Theme.disabledTextColor
                    Kirigami.FormData.label: ""
                    visible: dialog.mainGooseSupported
                    text: qsTr("Requires grouse-tools with the assistant-state backend on the goose host.")
                }

                Controls.Label {
                    text: qsTr("Connection")
                    font.bold: true
                    Kirigami.FormData.label: ""
                }
                Controls.TextField {
                    id: hostField
                    Kirigami.FormData.label: qsTr("Host / tailnet IP:")
                    placeholderText: qsTr("e.g. 192.168.1.5 or host.example.net")
                }
                Controls.TextField {
                    id: portField
                    Kirigami.FormData.label: qsTr("Port:")
                    inputMethodHints: Qt.ImhDigitsOnly
                    placeholderText: qsTr("3284")
                }
                Controls.CheckBox {
                    id: tlsBox
                    text: qsTr("Use TLS (wss)")
                    Kirigami.FormData.label: qsTr("Transport:")
                }
                // WebPKI verification is the default (core, Android, desktop).
                // This opt-out exists only for self-signed tailnet hosts: with it
                // on, ANY certificate is accepted, so an attacker on the network
                // path can impersonate the server and read the X-Secret-Key.
                Controls.CheckBox {
                    id: insecureTlsBox
                    text: qsTr("Skip TLS certificate verification (insecure)")
                    enabled: tlsBox.checked
                    Kirigami.FormData.label: qsTr("Certificate:")
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: qsTr("Only for self-signed servers on a trusted private network.")
                }
                Controls.Label {
                    visible: tlsBox.checked
                    text: insecureTlsBox.checked
                          ? qsTr("WARNING: certificate verification is OFF. An attacker on the network path can impersonate the server and steal your X-Secret-Key.")
                          : qsTr("WebPKI verification is ON. Enable the opt-out only for a self-signed server on a trusted private network.")
                    color: insecureTlsBox.checked ? Kirigami.Theme.negativeTextColor
                                                  : Kirigami.Theme.disabledTextColor
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    Kirigami.FormData.label: ""
                }
                // A private CA (the phone's PEM field; here a file, because a
                // certificate is a file on a Linux desktop). Read at connect time.
                RowLayout {
                    Layout.fillWidth: true
                    Kirigami.FormData.label: qsTr("Private CA:")
                    Controls.TextField {
                        id: caCertField
                        Layout.fillWidth: true
                        placeholderText: qsTr("PEM file (optional)")
                    }
                    Controls.Button {
                        text: qsTr("Browse…")
                        onClicked: caCertDialog.open()
                    }
                }
                Controls.TextField {
                    id: keyField
                    Kirigami.FormData.label: qsTr("Secret key:")
                    echoMode: TextInput.Password
                }
                // Probe the endpoint with the current fields (committed first —
                // Settings persists on close, so the fields aren't on Mgr yet).
                Controls.Button {
                    Layout.fillWidth: true
                    implicitHeight: Kirigami.Units.gridUnit * 2
                    text: qsTr("Test connection")
                    icon.name: "network-connect"
                    Kirigami.FormData.label: ""
                    onClicked: {
                        dialog.commit()
                        dialog.testing = true
                        dialog.testMessage = qsTr("Testing…")
                        Mgr.testConnection()
                    }
                }
                Controls.Label {
                    visible: dialog.testMessage.length > 0
                    text: dialog.testMessage
                    color: dialog.testing ? Kirigami.Theme.textColor
                                          : (dialog.testOk ? Kirigami.Theme.positiveTextColor
                                                           : Kirigami.Theme.negativeTextColor)
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    Kirigami.FormData.label: ""
                }

                Controls.Label {
                    text: qsTr("Sessions")
                    font.bold: true
                    Kirigami.FormData.label: ""
                    Layout.topMargin: Kirigami.Units.gridUnit
                }
                Controls.TextField {
                    id: cwdField
                    Kirigami.FormData.label: qsTr("Working directory:")
                    placeholderText: qsTr("e.g. /home/colin/Projects/Inbox")
                }
                Controls.CheckBox {
                    id: autoBox
                    text: qsTr("Connect automatically on launch")
                    Kirigami.FormData.label: qsTr("Startup:")
                }
                // Desktop notifications come from this client's own connection (turn
                // finished, approval needed, a session changed elsewhere) — no server
                // support involved. Shown only when the window isn't the active one.
                Controls.CheckBox {
                    id: notifyBox
                    text: qsTr("Notify when the window isn't focused")
                    Kirigami.FormData.label: qsTr("Notifications:")
                }
                // Picker noise control: goose's inventory marks which providers are actually
                // configured; this hides the rest. The current pick is always kept.
                Controls.CheckBox {
                    id: configuredOnlyBox
                    visible: dialog.mainGooseSupported
                    text: qsTr("Show configured providers only")
                    Kirigami.FormData.label: qsTr("Providers:")
                }
                // UnifiedPush is receive-only here: the app registers with the desktop's
                // distributor and shows whatever your own senders POST to that endpoint.
                // A stock goose server never pushes — nothing depends on this.
                Controls.CheckBox {
                    id: pushBox
                    visible: dialog.mainGooseSupported
                    enabled: featuresBox.checked && grouseToolsBox.checked
                    text: qsTr("Register with the desktop's UnifiedPush distributor")
                    Kirigami.FormData.label: qsTr("Push:")
                    onToggled: if (dialog.mainGooseSupported) Push.enabled = checked
                }
                Controls.TextField {
                    readOnly: true
                    visible: Push.endpoint.length > 0
                    text: Push.endpoint
                    Kirigami.FormData.label: qsTr("Push endpoint:")
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: qsTr("What your own sender POSTs to (receive-only)")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    visible: Push.status.length > 0
                    text: qsTr("UnifiedPush: %1 — receive-only; your own scripts are the sender.").arg(Push.status)
                    color: Kirigami.Theme.disabledTextColor
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                }

                Controls.Label {
                    text: qsTr("Features")
                    font.bold: true
                    Kirigami.FormData.label: ""
                    Layout.topMargin: Kirigami.Units.gridUnit
                }
                // Off by default: roam peers are a separate iroh transport, not the
                // home server, so the tab (and stored peers) stay dormant until asked.
                Controls.CheckBox {
                    id: roamBox
                    text: qsTr("Show the Roam tab")
                    Kirigami.FormData.label: qsTr("Roam:")
                }
                // A run of tool calls is labelled with a short model-written line
                // instead of a bare count. Costs one small inference per turn, on a
                // hidden session that never appears as a chat.
                Controls.CheckBox {
                    id: runSummariesBox
                    visible: dialog.mainGooseSupported
                    text: qsTr("Summarize tool runs with the model")
                    Kirigami.FormData.label: qsTr("Tool runs:")
                }
                // A phone camera photo rides every turn's prompt as megabytes of
                // base64; downscaling to a generous long edge keeps the vision
                // content and drops the bytes ~10x. Off sends the original pixels.
                Controls.CheckBox {
                    id: rescaleBox
                    text: qsTr("Rescale attached images for sending")
                    Kirigami.FormData.label: qsTr("Images:")
                }
                // Debug surface: the core's turn log (and the live turn state under the
                // working indicator). Both show internal state rather than conversation,
                // so they are opt-in and off by default.
                Controls.CheckBox {
                    id: debugBox
                    text: qsTr("Developer diagnostics")
                    Kirigami.FormData.label: qsTr("Debug:")
                }
                Controls.Button {
                    text: qsTr("Turn log…")
                    icon.name: "view-list-text"
                    enabled: debugBox.checked
                    Kirigami.FormData.label: ""
                    onClicked: {
                        // Commit first (the log dialog reads Mgr.debugTools) and close
                        // this one, so two modals are not stacked on each other.
                        dialog.commit()
                        dialog.close()
                        dialog.openTurnLog()
                    }
                }

                Controls.Label {
                    visible: dialog.mainGooseSupported
                    text: qsTr("Dev")
                    font.bold: true
                    Kirigami.FormData.label: ""
                    Layout.topMargin: Kirigami.Units.gridUnit
                }
                // GLOBAL, not per chat: "my dev chats get a second opinion" is a
                // property of how you work, and a per-session flag would be one more
                // thing to remember to set. Each review is a real model call on a
                // hidden session, which is why it is off until asked for.
                Controls.CheckBox {
                    id: advisorBox
                    visible: dialog.mainGooseSupported
                    enabled: featuresBox.checked
                    text: qsTr("Review each dev turn with an advisor")
                    Kirigami.FormData.label: qsTr("Advisor:")
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap

                    Layout.maximumWidth: Math.max(0, form.width - Kirigami.Units.gridUnit * 4)
                    color: Kirigami.Theme.disabledTextColor
                    Kirigami.FormData.label: ""
                    visible: dialog.mainGooseSupported
                    text: qsTr("One extra model call per dev turn; its notes land in the transcript.")
                }
                // Which model the advisor asks. Server-owned, so it stays editable
                // even while this client's toggle is off: it is one setting shared
                // by every client that talks to this server.
                RowLayout {
                    Layout.fillWidth: true
                    visible: dialog.mainGooseSupported
                    spacing: Kirigami.Units.smallSpacing
                    Kirigami.FormData.label: qsTr("Advisor model:")

                    Controls.Label {
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                        text: dialog.advisorDisplay
                    }
                    Controls.Button {
                        text: qsTr("Change…")
                        onClicked: dialog.openAdvisorEditor()
                    }
                    Controls.Button {
                        // Only offered when there is something to clear: the
                        // unset state is already "Chat's model". A stray provider
                        // with no model counts — it is inert server-side, and this
                        // is the only place that can delete it.
                        visible: dialog.advisorModelSet || dialog.advisorProviderValue.length > 0
                        text: qsTr("Clear")
                        onClicked: dialog.clearAdvisor()
                    }
                }

                Kirigami.Separator {
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.smallSpacing
                    Layout.bottomMargin: Kirigami.Units.smallSpacing
                }
                // Disconnect lives here (the sidebar only offers Connect).
                Controls.Button {
                    visible: Mgr.online
                    text: qsTr("Disconnect")
                    icon.name: "network-disconnect"
                    Kirigami.FormData.label: ""
                    onClicked: Mgr.disconnect()
                }
                // Global tools (config.yaml extensions) are reached from Settings,
                // not the sidebar.
                Controls.Button {
                    visible: dialog.mainGooseSupported
                    text: qsTr("Global tools…")
                    icon.name: "configure"
                    Kirigami.FormData.label: ""
                    onClicked: { dialog.close(); dialog.openGlobalTools() }
                }
                // The raw config editor sits beside Global tools: both are
                // server-owned settings, and neither belongs in a chat.
                Controls.Button {
                    visible: dialog.mainGooseSupported
                    text: qsTr("Goose config…")
                    icon.name: "document-edit"
                    Kirigami.FormData.label: ""
                    onClicked: { dialog.close(); dialog.openGooseConfig() }
                }
            }
        }
    }

    // Picking the CA file: QML's own dialog, so the path is a real file the user can
    // see (no typing a path from memory).
    FileDialog {
        id: caCertDialog
        title: qsTr("Choose a CA certificate")
        nameFilters: [qsTr("Certificates (*.pem *.crt *.cer)"), qsTr("All files (*)")]
        // toLocalFile() decodes: stripping "file://" by hand leaves %20 in any path
        // with a space (the export dialog's lesson).
        onAccepted: caCertField.text = selectedFile.toLocalFile()
    }

    // The list-first advisor picker (grouse#49), the same sheet the roam endpoint's
    // row opens: provider chips over THIS server's inventory, then its models. It
    // writes the keys (and "Server default" deletes them), so there is no Save here.
    AdvisorModelDialog {
        id: advisorModelDialog
        parent: Overlay.overlay
        inventory: dialog.mainGooseSupported ? Mgr.providerInventory : []
        onClosed: dialog.refreshAdvisorConfig()
    }
}
