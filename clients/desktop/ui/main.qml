import QtQuick
import QtQuick.Controls
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import Grouse 1.0
import org.kde.kirigami as Kirigami

// Controls.ApplicationWindow (not Kirigami.ApplicationWindow): its contentItem
// is built-in/read-only, so a sidebar+page layout can't be injected there.
// A plain QQC window lets us own the whole content layout.
Controls.ApplicationWindow {
    id: root
    title: qsTr("Grouse") + " — " + (Mgr.currentSessionTitle)
    visible: true

    Kirigami.Theme.colorSet: Kirigami.Theme.Window

    width: 1120
    height: 720
    minimumWidth: 760
    minimumHeight: 480

    /// The sidebar row the arrow keys are on, as a model index; -1 = none yet.
    /// The rows are plain Items, so the highlight is this page-level index rather
    /// than the view's currentIndex.
    property int keyboardRow: -1

    /// Step to the next/previous row that is not a group header, keeping it on
    /// screen. Headers are skipped because Enter on one does nothing.
    function moveKeyboardRow(step) {
        const n = Mgr.sessionsModel ? Mgr.sessionsModel.count : 0
        let i = keyboardRow
        for (let guard = 0; guard <= n; ++guard) {
            i = i < 0 ? (step > 0 ? 0 : n - 1) : i + step
            if (i < 0 || i >= n)
                return
            if (!Mgr.sessionsModel.headerAt(i)) {
                keyboardRow = i
                sessionList.positionViewAtIndex(i, ListView.Contain)
                return
            }
        }
    }

    function openKeyboardRow() {
        if (keyboardRow < 0)
            return
        const id = Mgr.sessionsModel.sessionIdAt(keyboardRow)
        if (id.length > 0)
            Mgr.openSession(id)
    }

    // Keep sidebar text on whole device-independent pixels. Fractional point
    // sizes and alpha-blended glyphs are especially soft at 125/150% scaling.
    readonly property int sidebarTextSize: Math.max(12, Math.round(Kirigami.Theme.defaultFont.pixelSize))
    readonly property int sidebarSmallTextSize: Math.max(11, Math.round(sidebarTextSize * 0.86))

    // Sidebar pane: "main" = the home server's sessions, "roam" = roam peers.
    property string sidebarTab: "main"
    /// The next New chat is a dev chat (grouse#56). Cleared after creating one, so a
    /// single dev chat does not silently make every later chat dev.
    property bool newChatDevMode: false

    // True while startup is actively connecting / loading the session list;
    // drives the sidebar's "Loading sessions…" overlay.
    function startingUp() {
        const s = Mgr.status
        return s.startsWith("connecting") || s.startsWith("connected") || s === "loading…"
    }

    // Ctrl+F reaches the drawer's search (the phone has one): a tree of projects and
    // chats is unfindable by eye once it grows, and Tab would take several presses.
    Shortcut {
        sequence: "Ctrl+F"
        onActivated: chatSearch.forceActiveFocus()
    }

    // Landing-page provider/model pickers, fed from the staging session's
    // config options (Mgr.config) — same shape ChatPage's header selectors use.
    function landingFindOption(id) {
        for (var i = 0; i < Mgr.config.length; i++)
            if (Mgr.config[i].id === id) return Mgr.config[i]
        return null
    }
    function landingProviderChoices() {
        const o = root.landingFindOption("provider")
        // Same configured-only rule as the in-chat strip (Manager owns it).
        return o ? Mgr.filterConfiguredProviders(o.choices, o.currentValue) : []
    }
    function landingModelChoices() {
        const o = root.landingFindOption("model")
        return o ? o.choices : []
    }
    /// "Provider · model" for the landing button. Names, not ids — both lists come
    /// from the staging session's own ConfigOption.
    function landingChoiceName(list, value) {
        for (var i = 0; i < list.length; i++)
            if (list[i].value === value) return list[i].name
        return value
    }
    function landingModelText() {
        const p = root.landingFindOption("provider")
        const m = root.landingFindOption("model")
        const prov = p ? root.landingChoiceName(root.landingProviderChoices(), p.currentValue) : ""
        const model = m ? root.landingChoiceName(root.landingModelChoices(), m.currentValue) : ""
        if (model.length === 0) return prov.length > 0 ? prov : qsTr("Model")
        return (prov.length > 0 ? prov + " · " : "") + model
    }

    Controls.SplitView {
        anchors.fill: parent
        orientation: Qt.Horizontal

        // ----- left sidebar: controls + session list -----
        // SplitView renders a native resize handle on the shared edge and sizes
        // this panel, so no manual border/separator (that drew a hard black
        // outline and sat off-alignment in non-native themes).
        Rectangle {
            SplitView.preferredWidth: 320
            SplitView.minimumWidth: 240
            SplitView.maximumWidth: 520
            SplitView.fillHeight: true
            color: Kirigami.Theme.alternateBackgroundColor

            ColumnLayout {
                anchors.fill: parent
                anchors.topMargin: Kirigami.Units.largeSpacing
                anchors.leftMargin: Kirigami.Units.largeSpacing
                anchors.rightMargin: Kirigami.Units.largeSpacing
                // The chat input reaches the window bottom; keep the sidebar footer on that
                // same baseline instead of lifting it by the usual panel padding.
                anchors.bottomMargin: 0
                spacing: Kirigami.Units.smallSpacing * 1.25

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        text: qsTr("Main")
                        checkable: true
                        checked: root.sidebarTab === "main"
                        Layout.fillWidth: true
                        font.weight: Font.DemiBold
                        font.pixelSize: root.sidebarTextSize
                        onClicked: {
                            root.sidebarTab = "main"
                            Mgr.setActiveTab("main")
                        }
                    }
                    Controls.Button {
                        text: qsTr("Roam")
                        visible: Mgr.roamEnabled
                        checkable: true
                        checked: root.sidebarTab === "roam"
                        Layout.fillWidth: true
                        font.weight: Font.DemiBold
                        font.pixelSize: root.sidebarTextSize
                        onClicked: root.sidebarTab = "roam"
                    }
                }

                Item {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: root.sidebarTab === "main"

                // Filter the drawer by title/snippet. The C++ model owns the rule
                // (SessionListModel::setFilter), so a session refresh keeps it.
                Controls.TextField {
                    id: chatSearch
                    anchors.top: parent.top
                    anchors.left: parent.left
                    anchors.right: parent.right
                    placeholderText: qsTr("Search chats")
                    onTextChanged: Mgr.sessionsModel.setFilter(text)
                }
                Controls.Label {
                    visible: chatSearch.text.length > 0 && Mgr.sessionsModel.count === 0
                    anchors.centerIn: parent
                    width: parent.width - Kirigami.Units.gridUnit
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.Wrap
                    text: qsTr("No chats match “%1”").arg(chatSearch.text)
                    color: Kirigami.Theme.disabledTextColor
                    font.pixelSize: root.sidebarSmallTextSize
                }

                ListView {
                    id: sessionList
                    // Keyboard navigation: Up/Down walk the session rows (headers are
                    // skipped), Enter opens the highlighted one, and the composer is one
                    // Ctrl+L away. The rows are plain Items, so the highlight is a
                    // page-level index rather than the view's currentIndex.
                    focus: visible
                    activeFocusOnTab: true
                    highlightMoveDuration: 0
                    Keys.onUpPressed: root.moveKeyboardRow(-1)
                    Keys.onDownPressed: root.moveKeyboardRow(1)
                    Keys.onReturnPressed: root.openKeyboardRow()
                    Keys.onEnterPressed: root.openKeyboardRow()
                    // The old pinned "Sessions" rail is gone; the list starts
                    // at the top of the column.
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: chatSearch.bottom
                    anchors.topMargin: Kirigami.Units.smallSpacing
                    anchors.bottom: parent.bottom
                    clip: true
                    model: Mgr.sessionsModel
                    spacing: Kirigami.Units.smallSpacing
                    // The model emits a flat tree: a top-level "Projects" section
                    // wrapping each project group, then "Chats", then remote
                    // peers, each collapsible group followed by its sessions. A
                    // single delegate branches on model.header and nest depth.
                    delegate: Item {
                        id: del
                        // The vertical ScrollBar overlays the viewport, so a row at the
                        // full width puts its elided tail (and any trailing badge) under
                        // the bar. Reserve the bar's width, like the dialogs and bubbles.
                        width: ListView.view.width - Kirigami.Units.gridUnit
                        readonly property bool isHeader: header
                        readonly property bool isProject: isHeader && String(section).startsWith("proj:")
                        readonly property bool isPeer: isHeader && String(section).startsWith("peer:")
                        readonly property bool isProjects: isHeader && String(section) === "projects"
                        readonly property bool sel: !isHeader
                            && (sessionid === Mgr.currentSessionId
                                || index === root.keyboardRow)
                        // Archived by the server: the row stays in the list (the flag
                        // rides the model now) but reads as put away, and its menu
                        // offers the way back instead of another Archive.
                        readonly property bool isArchived: archived === true
                        // The vertical ScrollBar overlays the viewport (same as the
                        // transcript's scrollbarReserve); the highlight must stop
                        // before it, or hover/selection paint underneath the bar.
                        readonly property bool scrollbarShown: sessionList.ScrollBar.vertical.visible
                        // The sidebar is a tree: "Projects" wraps each project, which
                        // wraps its sessions. `nest` is this row's depth under a
                        // collapsible group (0 = top level): project headers and
                        // peer/filed sessions sit one step in, project sessions two.
                        // Driven here (not in the model) so the row keeps its roles.
                        readonly property int nest: isHeader
                            ? (isProject ? 1 : 0)
                            : (String(section).startsWith("proj:") ? 2
                               : String(section).startsWith("peer:") ? 1 : 0)
                        height: isHeader ? headerRect.implicitHeight
                                         : Math.max(52, col.implicitHeight + Kirigami.Units.smallSpacing * 3)

                        // ---------- group header row ----------
                        Rectangle {
                            id: headerRect
                            visible: del.isHeader
                            width: parent.width
                            implicitHeight: Kirigami.Units.gridUnit * 2
                            radius: Kirigami.Units.smallSpacing
                            color: "transparent"
                            // The project highlight must never run under the overlay
                            // ScrollBar. Reserve the same gutter the row content
                            // already does (unconditionally — the scrollbar reserves
                            // this inset whether or not it is currently shown), so
                            // the highlight always stops short of the bar.
                            Rectangle {
                                anchors.fill: parent
                                // The vertical ScrollBar OVERLAYS the viewport and is one
                                // smallSpacing wide: reserving 1.75 gridUnits (the chat
                                // bubble's reserve, next to a 400px column) left a dead
                                // strip between the project band and the sidebar edge
                                // (reported with a screenshot, 2026-11-30).
                                anchors.rightMargin: Kirigami.Units.smallSpacing * 2
                                radius: Theme.radius.sm
                                color: del.isProject ? Qt.rgba(Kirigami.Theme.highlightColor.r,
                                                               Kirigami.Theme.highlightColor.g,
                                                               Kirigami.Theme.highlightColor.b, 0.12)
                                                      : "transparent"
                            }
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: Kirigami.Units.smallSpacing + del.nest * Kirigami.Units.gridUnit * 0.5
                                anchors.rightMargin: Kirigami.Units.smallSpacing * 2.5
                                spacing: Kirigami.Units.smallSpacing

                                // Caret toggles the group open/collapsed.
                                Item {
                                    Layout.preferredWidth: 18
                                    Layout.preferredHeight: 18
                                    Kirigami.Icon {
                                        anchors.centerIn: parent
                                        source: collapsed ? "arrow-right" : "arrow-down"
                                        implicitWidth: 12
                                        implicitHeight: 12
                                    }
                                    MouseArea {
                                        anchors.fill: parent
                                        onClicked: Mgr.sessionsModel.toggleSection(section)
                                    }
                                }
                                Kirigami.Icon {
                                    source: del.isProject ? "folder" : del.isPeer ? "applications-internet" : ""
                                    implicitWidth: 16
                                    implicitHeight: 16
                                    visible: source.length > 0
                                }
                                Controls.Label {
                                    text: title
                                    textFormat: Text.PlainText
                                    font.weight: Font.DemiBold
                                    // Project names read bigger than session text.
                                    font.pixelSize: root.sidebarTextSize + 2
                                    color: Kirigami.Theme.textColor
                                    renderType: Text.NativeRendering
                                    elide: Text.ElideRight
                                    Layout.fillWidth: true
                                }
                                Controls.Label {
                                    text: count + " " + qsTr("chats")
                                    color: Kirigami.Theme.disabledTextColor
                                    font.pixelSize: root.sidebarSmallTextSize
                                    renderType: Text.NativeRendering
                                    // The top Projects band shows the New-project
                                    // button where its aggregate count used to be.
                                    visible: !del.isProjects
                                }
                                Controls.ToolButton {
                                    visible: del.isProjects
                                    text: qsTr("New project")
                                    display: Controls.AbstractButton.IconOnly
                                    icon.name: "project-development-new"
                                    onClicked: newProjectDialog.open()
                                    ToolTip.visible: hovered
                                    ToolTip.text: qsTr("New project")
                                }
                            }
                            // Left-click a project opens its summary; right-click
                            // shows the project menu.
                            MouseArea {
                                id: headerMouse
                                // Stop short of the right-hand button column on
                                // the top Projects row so New project stays clickable.
                                anchors.left: parent.left
                                anchors.right: parent.right
                                anchors.rightMargin: del.isProjects
                                                   ? Kirigami.Units.gridUnit * 3 : 0
                                anchors.top: parent.top
                                anchors.bottom: parent.bottom
                                anchors.leftMargin: Kirigami.Units.gridUnit * 1.75
                                hoverEnabled: true
                                acceptedButtons: Qt.LeftButton | Qt.RightButton
                                onClicked: (e) => {
                                    if (e.button === Qt.RightButton) {
                                        if (del.isProject) {
                                            projectMenu.targetId = section.substring(5)
                                            projectMenu.targetName = title
                                            var pos = headerMouse.mapToItem(root.contentItem, e.x, e.y)
                                            projectMenu.popup(pos.x, pos.y)
                                        }
                                    } else if (del.isProject) {
                                        projectDialog.openFor(section.substring(5), title)
                                    }
                                }
                            }
                        }

                        // ---------- session row ----------
                        Rectangle {
                            visible: !del.isHeader && del.nest > 0
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                            anchors.leftMargin: Kirigami.Units.smallSpacing * 1.5
                            anchors.rightMargin: Kirigami.Units.smallSpacing * 2
                            radius: Theme.radius.sm
                            color: Kirigami.Theme.alternateBackgroundColor
                            opacity: 0.34
                        }

                        // Continuous guide for sessions nested under a group.
                        Rectangle {
                            visible: !del.isHeader && del.nest > 0
                            width: 2
                            radius: 1
                            anchors.left: parent.left
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                            anchors.leftMargin: Kirigami.Units.smallSpacing
                            color: Kirigami.Theme.highlightColor
                            opacity: 0.45
                        }

                        Rectangle {
                            visible: !del.isHeader
                            anchors.fill: parent
                            anchors.rightMargin: del.scrollbarShown
                                ? Kirigami.Units.smallSpacing * 2 : 0
                            radius: Theme.radius.sm
                            color: del.sel ? Kirigami.Theme.highlightColor
                                           : mouse.containsMouse ? Kirigami.Theme.backgroundColor : "transparent"
                            opacity: del.sel ? 0.28 : mouse.containsMouse ? 0.55 : 0
                        }

                        Rectangle {
                            visible: !del.isHeader && del.sel
                            width: 3
                            radius: 2
                            color: Kirigami.Theme.highlightColor
                            anchors.left: parent.left
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                        }

                        Column {
                            id: col
                            visible: !del.isHeader
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            anchors.leftMargin: Kirigami.Units.smallSpacing + del.nest * Kirigami.Units.gridUnit * 0.5
                            anchors.rightMargin: Kirigami.Units.smallSpacing * 2.5
                            spacing: 3
                            RowLayout {
                                width: parent.width
                                spacing: 2
                                // "</>" marks a dev session. The mode is fixed at
                                // creation (a tag the server stores and never returns),
                                // so this is a readout, not a toggle — the choice is at
                                // "New Chat", not here. An ICON (`</>` strokes in the
                                // app's own resources), not three characters: it scales
                                // with the icon set and takes the theme colour.
                                Kirigami.Icon {
                                    visible: dev === true
                                    source: "qrc:/icons/dev-mode-symbolic.svg"
                                    // isMask is what makes `color` mean anything: Kirigami's
                                    // non-mask shader paints the file's own pixels, and these
                                    // SVGs are drawn in #000000 (black glyphs on a dark
                                    // sidebar). The mask shader tints the alpha instead.
                                    isMask: true
                                    color: Kirigami.Theme.highlightColor
                                    implicitWidth: Kirigami.Units.iconSizes.small
                                    implicitHeight: Kirigami.Units.iconSizes.small
                                }
                                Kirigami.Icon {
                                    visible: dev !== true
                                    source: "qrc:/icons/chat-symbolic.svg"
                                    isMask: true
                                    color: Kirigami.Theme.disabledTextColor
                                    implicitWidth: Kirigami.Units.iconSizes.small
                                    implicitHeight: Kirigami.Units.iconSizes.small
                                }
                                Controls.Label {
                                    id: sessionTitle
                                    text: title
                                    textFormat: Text.PlainText
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    color: del.isArchived ? Kirigami.Theme.disabledTextColor
                                                          : Kirigami.Theme.textColor
                                    font.weight: del.sel ? Font.DemiBold : Font.Normal
                                    font.pixelSize: root.sidebarTextSize
                                    renderType: Text.NativeRendering
                                    // Two chats sharing a long prefix read the same when
                                    // elided; the full title is one hover away.
                                    Controls.ToolTip.visible: mouse.containsMouse && sessionTitle.truncated
                                    Controls.ToolTip.text: title
                                }
                            }
                            Controls.Label {
                                id: sessionSnippet
                                // Header rows lack the snippet/messagecount roles — guard
                                // so the binding doesn't throw while the column is hidden.
                                text: snippet && snippet.length > 0 ? snippet : (messagecount || 0) + " msg"
                                textFormat: Text.PlainText
                                width: parent.width
                                elide: Text.ElideRight
                                color: Kirigami.Theme.disabledTextColor
                                visible: text.length > 0
                                font.pixelSize: root.sidebarSmallTextSize
                                renderType: Text.NativeRendering
                                Controls.ToolTip.visible: mouse.containsMouse && sessionSnippet.truncated
                                Controls.ToolTip.text: text
                            }
                        }

                        MouseArea {
                            id: mouse
                            visible: !del.isHeader
                            anchors.fill: parent
                            hoverEnabled: true
                            acceptedButtons: Qt.LeftButton | Qt.RightButton
                            onClicked: (e) => {
                                if (e.button === Qt.RightButton) {
                                    sessionMenu.targetSessionId = sessionid
                                    sessionMenu.targetTitle = title
                                    sessionMenu.targetProject = projectid
                                    sessionMenu.targetArchived = del.isArchived
                                    // popup(x,y) is relative to the menu's parent
                                    // (the window), so map from the MouseArea's local coords.
                                    var pos = mouse.mapToItem(root.contentItem, e.x, e.y)
                                    sessionMenu.popup(pos.x, pos.y)
                                } else {
                                    // Clicking a row also arms the arrow keys: a
                                    // Flickable does not take focus from a click, so
                                    // without this Up/Down after selecting a chat went
                                    // nowhere.
                                    root.keyboardRow = index
                                    sessionList.forceActiveFocus()
                                    Mgr.openSession(sessionid)
                                }
                            }
                        }
                    }
                    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                }

                // Overlay shown while the first session/list is still in flight.
                Column {
                    anchors.centerIn: parent
                    visible: root.startingUp() && Mgr.sessions.length === 0
                    spacing: Kirigami.Units.smallSpacing
                    BusyIndicator {
                        anchors.horizontalCenter: parent.horizontalCenter
                        running: parent.visible
                    }
                    Controls.Label {
                        text: qsTr("Loading sessions…")
                        anchors.horizontalCenter: parent.horizontalCenter
                        color: Kirigami.Theme.disabledTextColor
                        font.pixelSize: root.sidebarSmallTextSize
                        renderType: Text.NativeRendering
                    }
                }
                } // end session list wrapper

                // ---------- Roam pane: endpoints + their sessions ----------
                Item {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: root.sidebarTab === "roam"

                    ColumnLayout {
                        anchors.fill: parent
                        spacing: Kirigami.Units.smallSpacing

                        // Add-peer form (paste a card; the host must accept this
                        // device's key — shown below — via `roam peers accept`).
                        Controls.TextField {
                            id: roamLabelField
                            Layout.fillWidth: true
                            placeholderText: qsTr("Peer label (e.g. workstation)")
                            onAccepted: roamConnectClicked()
                        }
                        Controls.TextField {
                            id: roamCardField
                            Layout.fillWidth: true
                            placeholderText: qsTr("Paste goose+roam:// card")
                            onAccepted: roamConnectClicked()
                        }
                        function roamConnectClicked() {
                            const label = roamLabelField.text.trim()
                            const card = roamCardField.text.trim()
                            if (!label || !card) return
                            Mgr.connectRoam(card, label)
                            roamCardField.text = ""
                            root.sidebarTab = "roam"
                        }
                        Controls.Button {
                            text: qsTr("Connect roam peer")
                            icon.name: "network-connect"
                            Layout.fillWidth: true
                            onClicked: parent.roamConnectClicked()
                        }
                        // Shareable roam connection card. A host pastes the FULL
                        // card (`goose+roam://…`) into `roam peers accept`, not the
                        // public key — make it one-click copyable.
                        RowLayout {
                            Layout.fillWidth: true
                            visible: cardField.text.length > 0
                            spacing: Kirigami.Units.smallSpacing
                            Controls.TextField {
                                id: cardField
                                Layout.fillWidth: true
                                readonly property string fullCard: { Mgr.roamIdentity(); return Mgr.roamCard() }
                                text: fullCard
                                // Read-only: this is the string a host pastes, not an
                                // input. Typing over it broke the binding, so the field
                                // showed the edit while Copy still copied the real card.
                                readOnly: true
                                selectByMouse: true
                                font.pixelSize: root.sidebarSmallTextSize
                                wrapMode: Text.NoWrap
                                leftPadding: 8
                                rightPadding: 8
                            }
                            Controls.ToolButton {
                                text: qsTr("Copy card")
                                display: Controls.AbstractButton.IconOnly
                                icon.name: "edit-copy"
                                onClicked: Mgr.copyToClipboard(cardField.fullCard)
                                ToolTip.visible: hovered
                                ToolTip.text: qsTr("Copy this device's roam card")
                            }
                        }

                        ListView {
                            id: roamList
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            clip: true
                            // No ListView spacing: the gap between rows is drawn
                            // INSIDE each delegate instead (the painted rect is
                            // inset, the hit target is not). Spacing belongs to no
                            // delegate, so an inter-row gap was dead to hover and
                            // clicks — hovering the bottom edge of a session did
                            // nothing, and the pointer had to sit slightly above it.
                            spacing: 0
                            model: Mgr.roamModel
                            // Endpoint header rows + session rows (drop-down).
                            delegate: Item {
                                id: rdel
                                width: ListView.view.width - Kirigami.Units.gridUnit
                                readonly property bool isHeader: rowType === "header"
                                readonly property int rowHeight: isHeader
                                    ? Math.max(34, roamHeader.implicitHeight + Kirigami.Units.smallSpacing)
                                    : Math.max(44, rcol.implicitHeight + Kirigami.Units.smallSpacing * 2)
                                height: rowHeight

                                Rectangle {
                                    id: roamHeader
                                    visible: rdel.isHeader
                                    anchors.fill: parent
                                    // The row owns the full delegate box (hover/click);
                                    // only the painted pill is inset, which is what
                                    // keeps a visual gap between rows now that the
                                    // ListView has no spacing of its own.
                                    anchors.topMargin: Kirigami.Units.smallSpacing / 2
                                    anchors.bottomMargin: Kirigami.Units.smallSpacing / 2
                                    radius: Kirigami.Units.smallSpacing
                                    // Never an opaque background: a broken binding
                                    // here once left the header solid white. Keep the
                                    // base transparent; hover tints like the main
                                    // list's own headers.
                                    color: "transparent"
                                    Rectangle {
                                        anchors.fill: parent
                                        anchors.rightMargin: Kirigami.Units.smallSpacing * 2
                                        radius: Kirigami.Units.smallSpacing
                                        color: rhmouse.containsMouse
                                            ? Qt.rgba(Kirigami.Theme.highlightColor.r,
                                                      Kirigami.Theme.highlightColor.g,
                                                      Kirigami.Theme.highlightColor.b, 0.12)
                                            : "transparent"
                                    }
                                    MouseArea {
                                        id: rhmouse
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        onClicked: Mgr.toggleRoamPeer(label)
                                    }
                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.leftMargin: Kirigami.Units.smallSpacing
                                        anchors.rightMargin: Kirigami.Units.smallSpacing
                                        spacing: Kirigami.Units.smallSpacing
                                        // Caret mirrors the Projects/Chats headers;
                                        // rhmouse handles the click that toggles.
                                        Item {
                                            Layout.preferredWidth: 18
                                            Layout.preferredHeight: 18
                                            Kirigami.Icon {
                                                anchors.centerIn: parent
                                                source: expanded ? "arrow-down" : "arrow-right"
                                                implicitWidth: 12
                                                implicitHeight: 12
                                            }
                                        }
                                        Controls.Label {
                                            text: label
                                            textFormat: Text.PlainText
                                            font.weight: Font.DemiBold
                                            font.pixelSize: root.sidebarTextSize
                                            Layout.fillWidth: true
                                            elide: Text.ElideRight
                                            renderType: Text.NativeRendering
                                        }
                                        Rectangle {
                                            width: 8; height: 8; radius: 4
                                            color: connected
                                                ? Kirigami.Theme.positiveTextColor
                                                : Kirigami.Theme.negativeTextColor
                                            Layout.alignment: Qt.AlignVCenter
                                        }
                                        Controls.Label {
                                            text: status
                                            textFormat: Text.PlainText
                                            color: Kirigami.Theme.disabledTextColor
                                            font.pixelSize: root.sidebarSmallTextSize
                                            Layout.maximumWidth: 130
                                            elide: Text.ElideRight
                                            renderType: Text.NativeRendering
                                            // The row is narrow, so the raw dial error is
                                            // elided — hover to read the FULL status (the
                                            // only place the real failure cause is visible).
                                            ToolTip.visible: rhmouse.containsMouse && status.length > 0
                                            ToolTip.text: status
                                        }
                                        Controls.ToolButton {
                                            id: roamNewButton
                                            text: qsTr("New Chat")
                                            display: Controls.AbstractButton.TextBesideIcon
                                            icon.name: "document-new"
                                            font.pixelSize: root.sidebarSmallTextSize
                                            ToolTip.visible: hovered
                                            ToolTip.text: qsTr("New Chat on this peer — chat, dev, or in a chosen directory")
                                            // A menu, not a bare click: a mode is written at
                                            // `session/new` and cannot be changed afterwards, so
                                            // the choice has to happen here — the same shape as
                                            // the local sidebar's New Chat.
                                            onClicked: roamNewMenu.popup()
                                            Controls.Menu {
                                                // Comfortable outer margins: the stock popup padding sat the
                                                // first and last items almost flush with the border.
                                                leftPadding: Kirigami.Units.smallSpacing * 2
                                                rightPadding: Kirigami.Units.smallSpacing * 2
                                                topPadding: Kirigami.Units.smallSpacing
                                                bottomPadding: Kirigami.Units.smallSpacing
                                                id: roamNewMenu
                                                y: roamNewButton.height
                                                Controls.MenuItem {
                                                    text: qsTr("New chat")
                                                    icon.name: "document-new"
                                                    onTriggered: Mgr.newRoamSession(label)
                                                }
                                                Controls.MenuItem {
                                                    text: qsTr("New dev chat")
                                                    icon.name: "applications-development"
                                                    onTriggered: Mgr.newRoamSessionWithMode(label, "", "dev")
                                                }
                                                Controls.MenuSeparator {}
                                                Controls.MenuItem {
                                                    text: qsTr("New chat in a directory…")
                                                    onTriggered: {
                                                        roamNewChatDialog.targetLabel = label
                                                        roamNewChatDialog.suggestedCwd = Mgr.workingDir
                                                        roamNewChatDialog.mode = ""
                                                        roamNewChatDialog.open()
                                                    }
                                                }
                                            }
                                        }
                                        // This endpoint's OWN advisor model (grouse#49):
                                        // the pin is server config, so it has to be edited
                                        // on the box that will run the review.
                                        Controls.ToolButton {
                                            text: qsTr("Advisor model")
                                            display: Controls.AbstractButton.IconOnly
                                            icon.name: "settings-configure"
                                            onClicked: peerAdvisorDialog.openFor(label, connected)
                                            ToolTip.visible: hovered
                                            ToolTip.text: qsTr("Advisor model for this endpoint")
                                        }
                                        Controls.ToolButton {
                                            text: qsTr("Remove")
                                            display: Controls.AbstractButton.IconOnly
                                            icon.name: "edit-delete"
                                            onClicked: Mgr.disconnectRoam(label)
                                            ToolTip.visible: hovered
                                            ToolTip.text: qsTr("Disconnect this peer")
                                        }
                                    }
                                }

                                // Session row under the peer.
                                Rectangle {
                                    id: rrow
                                    visible: !rdel.isHeader
                                    anchors.fill: parent
                                    // Painted pill inset; the hit target below is not.
                                    anchors.topMargin: Kirigami.Units.smallSpacing / 2
                                    anchors.bottomMargin: Kirigami.Units.smallSpacing / 2
                                    radius: Kirigami.Units.smallSpacing
                                    color: rmouse.containsMouse
                                        ? Kirigami.Theme.highlightColor : "transparent"
                                    opacity: rmouse.containsMouse ? 0.2 : 1
                                    Column {
                                        id: rcol
                                        anchors.left: parent.left
                                        anchors.right: parent.right
                                        anchors.verticalCenter: parent.verticalCenter
                                        anchors.leftMargin: Kirigami.Units.gridUnit
                                        anchors.rightMargin: Kirigami.Units.smallSpacing
                                        spacing: 2
                                        RowLayout {
                                            width: parent.width
                                            spacing: 2
                                            // "</>" marks a dev session. The mode is fixed at
                                            // creation (a tag the server stores and never
                                            // returns), so this is a readout, not a toggle.
                                            // The dev marker is an ICON (`</>` strokes in the
                                            // app's own resources), not three characters: it
                                            // scales with the icon set and takes the theme colour.
                                            Kirigami.Icon {
                                                visible: dev === true
                                                source: "qrc:/icons/dev-mode-symbolic.svg"
                                                isMask: true
                                                color: Kirigami.Theme.highlightColor
                                                implicitWidth: Kirigami.Units.iconSizes.small
                                                implicitHeight: Kirigami.Units.iconSizes.small
                                            }
                                            Kirigami.Icon {
                                                visible: dev !== true
                                                source: "qrc:/icons/chat-symbolic.svg"
                                                isMask: true
                                                color: Kirigami.Theme.disabledTextColor
                                                implicitWidth: Kirigami.Units.iconSizes.small
                                                implicitHeight: Kirigami.Units.iconSizes.small
                                            }
                                            Controls.Label {
                                                text: title
                                                textFormat: Text.PlainText
                                                Layout.fillWidth: true
                                                elide: Text.ElideRight
                                                font.pixelSize: root.sidebarTextSize
                                                renderType: Text.NativeRendering
                                            }
                                        }
                                        Controls.Label {
                                            text: snippet && snippet.length > 0 ? snippet
                                                : (messageCount || 0) + " msg"
                                            textFormat: Text.PlainText
                                            width: parent.width
                                            elide: Text.ElideRight
                                            color: Kirigami.Theme.disabledTextColor
                                            visible: text.length > 0
                                            font.pixelSize: root.sidebarSmallTextSize
                                            renderType: Text.NativeRendering
                                        }
                                    }
                                }
                                // The hit target is the WHOLE delegate box, not the
                                // inset pill: the thin band either side of the pill
                                // used to belong to no row, so pointing at the bottom
                                // edge of a session highlighted (or opened) nothing.
                                MouseArea {
                                    id: rmouse
                                    anchors.fill: parent
                                    visible: !rdel.isHeader
                                    hoverEnabled: true
                                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                                    onClicked: (e) => {
                                        // Right-click reuses the sidebar's session menu: it is
                                        // already roam-aware (it hides "Move to project…" for
                                        // `roam:` ids) and the core routes session mutations to
                                        // the owning peer, so rename/archive/delete work on a
                                        // peer's chat without a second menu to keep in step.
                                        if (e.button === Qt.RightButton) {
                                            sessionMenu.targetSessionId = sessionId
                                            sessionMenu.targetTitle = title
                                            // No archived flag on a roam row: the core
                                            // stamps those false, so the menu always archives.
                                            const pos = rmouse.mapToItem(root.contentItem, e.x, e.y)
                                            sessionMenu.popup(pos.x, pos.y)
                                            return
                                        }
                                        Mgr.openRoamSession(label, sessionId, cwd)
                                    }
                                }
                            }
                            ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                        }
                    }
                }

                Kirigami.Separator { Layout.fillWidth: true }

                RowLayout {
                    Layout.fillWidth: true
                    visible: Mgr.online
                    spacing: Kirigami.Units.smallSpacing
                    // Equal halves: Skills, Recipes. Scheduler is folded into the
                    // Recipes dialog (a schedule is a recipe setting, not its own screen).
                    Controls.Button {
                        text: qsTr("Skills")
                        icon.name: "document-properties"
                        Layout.fillWidth: true
                        onClicked: skillsDialog.open()
                    }
                    Controls.Button {
                        text: qsTr("Recipes")
                        icon.name: "view-list-details"
                        Layout.fillWidth: true
                        onClicked: recipesDialog.open()
                    }
                }

                    // My Day: the assistant's own working state (open loops, work it
                    // handed over) plus the way into its thread. It owns the chat area
                    // while open, so it sits with the other surfaces, not in the list.
                    Controls.Button {
                        text: qsTr("My Day")
                        icon.name: "view-calendar-day"
                        Layout.fillWidth: true
                        visible: Mgr.features && Mgr.assistantStack
                        onClicked: Mgr.openMyDay()
                    }

                    // A mode is written at `session/new` and cannot be changed after,
                    // so the choice belongs here rather than in the chat — as a SWITCH
                    // beside the row (grouse#56), not a two-item dropdown: a plain chat
                    // is the default and must cost one click, and the label says which
                    // chat the row will make before it makes it.
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.smallSpacing
                        Controls.Button {
                            Layout.fillWidth: true
                            text: root.newChatDevMode ? qsTr("New dev chat") : qsTr("New chat")
                            icon.name: root.newChatDevMode ? "applications-development"
                                                           : "document-new"
                            onClicked: {
                                Mgr.newChatInMode(root.newChatDevMode ? "dev" : "")
                                // The next chat must not inherit the choice.
                                root.newChatDevMode = false
                            }
                            ToolTip.visible: hovered
                            ToolTip.text: root.newChatDevMode
                                          ? qsTr("Start a chat with the dev advisor, run labels and tools")
                                          : qsTr("Start an ordinary chat")
                        }
                        Controls.Label {
                            text: qsTr("Dev")
                            color: Kirigami.Theme.disabledTextColor
                            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
                        }
                        Controls.Switch {
                            checked: root.newChatDevMode
                            onToggled: root.newChatDevMode = checked
                            ToolTip.visible: hovered
                            ToolTip.text: qsTr("Make the next chat a dev chat")
                        }
                    }

                // Connect lives here; Disconnect lives in Settings.
                Controls.Button {
                    visible: !Mgr.online
                    text: qsTr("Connect")
                    icon.name: "network-connect"
                    Layout.fillWidth: true
                    onClicked: connectDialog.open()
                }

                    Controls.Button {
                        text: qsTr("Settings")
                    icon.name: "settings-configure"
                    Layout.fillWidth: true
                    onClicked: settingsDialog.open()
                }

            }
        }

        // ----- chat area -----
        // A direct pane of the window again, edge to edge. The per-chat panel is NOT a pane
        // of this SplitView any more: it lives inside ChatPage, between the header bar and
        // the composer, so those two run the chat's full width.
        Item {
            id: chatArea
            SplitView.fillWidth: true
            SplitView.fillHeight: true
            clip: true
            ChatPage {
                id: chatPage
                anchors.fill: parent
                visible: !Mgr.landingPage && !Mgr.myDayVisible
                // Clear is destructive: the panel asks, the window confirms.
                onClearRequested: clearConfirm.open()
            }

            // My Day takes the chat area over rather than becoming a fourth column:
            // it is a surface you go TO and come back from (`Mgr.closeMyDay`), and the
            // conversation it replaced is one click away in the sidebar.
            MyDayPage {
                id: myDayPage
                anchors.fill: parent
                visible: Mgr.myDayVisible
                onCloseItemRequested: (id, title, state) => closeItemDialog.openItem(id, title, state)
            }

            // Landing page: shown until a conversation is committed — cold
            // start, a disconnect, or after deleting the open chat. Cold start
            // connects and forms a fresh (empty) staging session, so the
            // provider/model pickers below have real choices; New chat steps
            // into that session with the chosen model.
            ColumnLayout {
                anchors.centerIn: parent
                spacing: Kirigami.Units.largeSpacing
                visible: Mgr.landingPage && !Mgr.myDayVisible

                BusyIndicator {
                    Layout.alignment: Qt.AlignHCenter
                    visible: root.startingUp()
                    running: root.startingUp()
                }
                Kirigami.Heading {
                    text: qsTr("Welcome to Grouse")
                    level: 2
                    horizontalAlignment: Text.AlignHCenter
                    Layout.alignment: Qt.AlignHCenter
                }
                Controls.Label {
                    text: root.startingUp() ? qsTr("Connecting…")
                          : Mgr.online ? qsTr("Start a new conversation, or pick one from the sidebar.")
                          : qsTr("Connect to your goose server to get started.")
                    horizontalAlignment: Text.AlignHCenter
                    Layout.alignment: Qt.AlignHCenter
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Button {
                    visible: Mgr.online
                    text: qsTr("New Chat")
                    icon.name: "document-new"
                    Layout.alignment: Qt.AlignHCenter
                    onClicked: Mgr.beginChat()
                }
                // Provider/model for the chat about to be started: one button into
                // the same list-first picker the in-chat strip opens (grouse#52). The
                // stacked combos asked the user to know which provider carried which
                // model, and neither popup showed the other's answer.
                Controls.Label {
                    visible: Mgr.online
                    text: qsTr("Model")
                    Layout.alignment: Qt.AlignHCenter
                    color: Kirigami.Theme.disabledTextColor
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                }
                Controls.Button {
                    visible: Mgr.online
                    Layout.alignment: Qt.AlignHCenter
                    implicitWidth: 280
                    text: root.landingModelText()
                    display: Controls.AbstractButton.TextBesideIcon
                    icon.name: "preferences-system-network"
                    onClicked: landingModelPicker.open()
                    ToolTip.visible: hovered
                    ToolTip.text: qsTr("Provider and model for the chat about to start")
                }
                Controls.Button {
                    visible: !Mgr.online
                    text: qsTr("Connect")
                    icon.name: "network-connect"
                    Layout.alignment: Qt.AlignHCenter
                    onClicked: connectDialog.open()
                }
            }
        }
    }

    Connections {
        target: Mgr
        function onPermissionRequested() {
            permissionDialog.pendingToolCallId = Mgr.permissionToolCallId()
            permissionDialog.appTitle = Mgr.permissionTitle()
            // Assigned, not bound: `Mgr.permissionOptions()` is an invokable, so a
            // binding on it would be evaluated once at start-up (empty) and the dialog
            // would never show the server's own answers — see PermissionDialog.qml.
            permissionDialog.options = Mgr.permissionOptions()
            permissionDialog.open()
        }
        // A form the server is parked on (elicitation or recipe parameters).
        // Opened from here, not from a binding, so an ALREADY-OPEN form is not
        // re-opened when a second request of the other family arrives.
        function onPendingFormChanged() {
            if (Mgr.pendingForm && Mgr.pendingForm.fields !== undefined
                    && Mgr.pendingForm.fields.length >= 0
                    && Object.keys(Mgr.pendingForm).length > 0) {
                if (!formDialog.opened) formDialog.open()
            } else if (formDialog.opened) {
                formDialog.close()
            }
        }
        // Roam is opt-in; if it is switched off while its pane is showing, fall
        // back to Main rather than leave an orphaned hidden tab selected.
        function onRoamEnabledChanged() {
            if (!Mgr.roamEnabled && root.sidebarTab === "roam")
                root.sidebarTab = "main"
        }
        // An endpoint's provider inventory arrived while its advisor sheet is open.
        function onPeerProvidersChanged() {
            if (peerAdvisorDialog.visible && peerAdvisorDialog.peer.length > 0)
                peerAdvisorDialog.inventory = Mgr.peerProviderInventory(peerAdvisorDialog.peer)
        }
    }

    // Clicking a project header shows its summary + root.
    ProjectDialog {
        id: projectDialog
    }

    ModelPickerDialog {
        id: landingModelPicker
        parent: Overlay.overlay
        heading: qsTr("Model for the new chat")
        providerChoices: root.landingProviderChoices()
        modelChoices: root.landingModelChoices()
        effortChoices: {
            const e = root.landingFindOption("thinking_effort")
            return e ? e.choices : []
        }
        currentProvider: { const o = root.landingFindOption("provider"); return o ? o.currentValue : "" }
        currentModel: { const o = root.landingFindOption("model"); return o ? o.currentValue : "" }
        currentEffort: { const o = root.landingFindOption("thinking_effort"); return o ? o.currentValue : "" }
        onProviderPicked: (value) => Mgr.setConfigOption("provider", value)
        onModelPicked: (value) => Mgr.setConfigOption("model", value)
        onEffortPicked: (value) => Mgr.setConfigOption("thinking_effort", value)
    }

    // ONE roam endpoint's advisor model (grouse#49): the pin lives in THAT box's
    // config, so the sheet reads and writes the endpoint, never this client.
    AdvisorModelDialog {
        id: peerAdvisorDialog
        parent: Overlay.overlay
        inventory: []
        // The inventory is an INVOKABLE answer, so it is pushed in rather than bound:
        // a binding would be evaluated once, before the peer has answered.
        function openFor(label, online) {
            peer = label
            endpointConnected = online === true
            inventory = Mgr.peerProviderInventory(label)
            open()
        }
    }

    // Clear is destructive in a way Compact is not: goose's /clear drops the conversation
    // history, so what the model knows about this chat starts empty — the transcript stays
    // in the sidebar, but the chat's continuity does not come back. Confirming is the whole
    // difference between "make room" and "start over".
    Controls.Dialog {
        id: clearConfirm
        title: qsTr("Clear this conversation")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("Start this chat over? Goose will not see the messages above.")
            }
        }
        onAccepted: Mgr.sendPrompt("/clear")
    }

    ConnectDialog {
        id: connectDialog
        onAccepted: Mgr.connectToServer()
    }

    SettingsDialog {
        id: settingsDialog
        onOpenGlobalTools: globalExtensionsDialog.open()
        onOpenTurnLog: if (Mgr.debugTools) turnLogDialog.open()
        onOpenGooseConfig: gooseConfigDialog.open()
    }

    SkillsDialog {
        id: skillsDialog
    }

    RecipesDialog {
        id: recipesDialog
    }

    GlobalExtensionsDialog {
        id: globalExtensionsDialog
    }

    GooseConfigDialog {
        id: gooseConfigDialog
    }

    // Closing an item from My Day. The outcome line is REQUIRED even though the tool
    // accepts an empty one: an item closed with no line is exactly what makes the next
    // briefing raise it again, so the primary button stays disabled until there is one.
    Controls.Dialog {
        id: closeItemDialog
        property string itemId: ""
        property string itemTitle: ""
        property string itemState: "done"
        readonly property bool closing: itemState === "done"
        modal: true
        width: 440
        height: 260
        title: closing ? qsTr("Done: %1").arg(itemTitle)
                       : qsTr("Not real: %1").arg(itemTitle)

        function openItem(id, title, state) {
            itemId = id
            itemTitle = title.length > 60 ? title.substring(0, 60) + "…" : title
            itemState = state
            outcomeField.text = ""
            open()
            outcomeField.focus = true
        }
        function submit() {
            const note = outcomeField.text.trim()
            if (note.length === 0)
                return
            Mgr.closeTask(itemId, itemState, note)
            close()
        }

        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: closeItemDialog.closing
                      ? qsTr("One line on what happened. The assistant records it as the outcome, "
                             + "which is what keeps the next briefing from raising this again.")
                      : qsTr("One line on why this was never a real task. The assistant learns "
                             + "from it and won't raise it again.")
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                renderType: Text.NativeRendering
            }
            Controls.TextField {
                id: outcomeField
                Layout.fillWidth: true
                placeholderText: qsTr("Outcome")
                onAccepted: closeItemDialog.submit()
            }
        }
        footer: Controls.DialogButtonBox {
            Controls.Button {
                text: closeItemDialog.closing ? qsTr("Close it") : qsTr("Drop it")
                enabled: outcomeField.text.trim().length > 0
                onClicked: closeItemDialog.submit()
            }
            Controls.Button {
                text: qsTr("Cancel")
                onClicked: closeItemDialog.close()
            }
        }
    }

    // Save-dialog for exporting a session's JSON (the URL-to-path strip mirrors
    // the Android client; Mgr.status reports "exported to …" when it lands).
    FileDialog {
        id: exportDialog
        title: qsTr("Export session")
        fileMode: FileDialog.SaveFile
        defaultSuffix: "json"
        nameFilters: [qsTr("JSON files (*.json)")]
        onAccepted: {
            // toLocalFile DECODES: stripping "file://" by hand left %20 in every
            // path that contained a space, and the core then reported "export
            // failed" for a directory the user can see.
            Mgr.exportSessionTo(sessionMenu.targetSessionId,
                                exportDialog.selectedFile.toLocalFile())
        }
    }

    // Right-click actions on a session in the sidebar (per-session rename /
    // archive / delete over ACP, mirroring grouse).
    Menu {
        // Comfortable outer margins: the stock popup padding sat the
        // first and last items almost flush with the border.
        leftPadding: Kirigami.Units.smallSpacing * 2
        rightPadding: Kirigami.Units.smallSpacing * 2
        topPadding: Kirigami.Units.smallSpacing
        bottomPadding: Kirigami.Units.smallSpacing
        id: sessionMenu
        property string targetSessionId
        property string targetTitle
        property string targetProject
        property bool targetArchived
        MenuItem {
            text: qsTr("Rename…")
            icon.name: "edit-rename"
            onTriggered: {
                renameDialog.sessionId = sessionMenu.targetSessionId
                renameDialog.sessionName = sessionMenu.targetTitle
                renameDialog.open()
            }
        }
        MenuItem {
            // One door, two directions: an archived chat's menu offers the way back.
            text: qsTr("Archive")
            icon.name: "content-loading"
            visible: !sessionMenu.targetArchived
            onTriggered: Mgr.archiveSession(sessionMenu.targetSessionId)
        }
        MenuItem {
            text: qsTr("Restore from archive")
            icon.name: "edit-undo"
            visible: sessionMenu.targetArchived
            onTriggered: Mgr.unarchiveSession(sessionMenu.targetSessionId)
        }
        MenuItem {
            text: qsTr("Move to project…")
            icon.name: "folder-move"
            visible: !sessionMenu.targetSessionId.startsWith("roam:")
            onTriggered: moveToProjectDialog.open()
        }
        MenuItem {
            text: qsTr("Export…")
            icon.name: "document-export"
            onTriggered: {
                var fname = (sessionMenu.targetTitle.replace(/[\\\/:*?"<>|]/g, "_") || "session") + ".json"
                var dir = (Mgr.workingDir || "").replace(/\/$/, "")
                // Encoded per segment: the prefill is a URL, and a space in the
                // working dir made the file dialog show %20 in its name field.
                exportDialog.currentFile = Qt.url(
                    "file://" + (dir + "/" + fname).split("/").map(encodeURIComponent).join("/"))
                exportDialog.open()
            }
        }
        MenuSeparator {}
        MenuItem {
            text: qsTr("Delete")
            icon.name: "edit-delete"
            onTriggered: deleteConfirm.dialogOpen()
        }
    }

    // Right-click actions on a project header.
    Menu {
        // Comfortable outer margins: the stock popup padding sat the
        // first and last items almost flush with the border.
        leftPadding: Kirigami.Units.smallSpacing * 2
        rightPadding: Kirigami.Units.smallSpacing * 2
        topPadding: Kirigami.Units.smallSpacing
        bottomPadding: Kirigami.Units.smallSpacing
        id: projectMenu
        property string targetId
        property string targetName
        MenuItem {
            text: qsTr("New Chat in this project")
            icon.name: "document-new"
            onTriggered: Mgr.newChatInProject(projectMenu.targetId)
        }
        MenuSeparator {}
        MenuItem {
            text: qsTr("Delete project…")
            icon.name: "edit-delete"
            onTriggered: deleteProjectConfirm.dialogOpen()
        }
    }

    // Move the selected session into a project (or back to "Chats" / unfiled).
    Controls.Dialog {
        id: moveToProjectDialog
        title: qsTr("Move to project")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        onAccepted: Mgr.moveSessionToProject(sessionMenu.targetSessionId, moveProjectCombo.currentValue)
        // Push the project list on every open: the dialogs are declared instances,
        // so a ListModel's Component.onCompleted would run once at startup — before
        // the sources/list reply has landed — and stay empty forever.
        function fillProjects() {
            const m = [{ id: "", name: qsTr("Chats (no project)") }]
            for (var i = 0; i < Mgr.projects.length; i++)
                m.push({ id: Mgr.projects[i].id, name: Mgr.projects[i].name })
            moveProjectCombo.model = m
            // Preselect the session's current project (index 0 = unfiled).
            let sel = 0
            for (var j = 0; j < m.length; j++)
                if (m[j].id === sessionMenu.targetProject) sel = j
            moveProjectCombo.currentIndex = sel
        }
        onOpened: fillProjects()
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("Project:") }
            Controls.ComboBox {
                id: moveProjectCombo
                Layout.fillWidth: true
                textRole: "name"
                valueRole: "id"
            }
        }
    }

    // Create a project (validated: lowercase letters, digits, hyphens).
    Controls.Dialog {
        id: newProjectDialog
        title: qsTr("New project")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        onOpened: Qt.callLater(function() { projectNameField.forceActiveFocus() })
        onAccepted: Mgr.createProject(projectNameField.text)
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("Name (lowercase letters, digits, hyphens):") }
            Controls.TextField {
                id: projectNameField
                Layout.fillWidth: true
                placeholderText: qsTr("e.g. cooking")
            }
        }
    }

    // New chat on a roam peer in a chosen working dir (long-press on that
    // peer's "+ New chat"). goose natively honors the cwd on session/new; a
    // blank entry falls back to the config working dir.
    Controls.Dialog {
        id: roamNewChatDialog
        title: qsTr("New Chat on peer")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        property string targetLabel: ""
        property string suggestedCwd: ""
        // "" (chat) or "dev" — written as the session's tag by THAT peer's goose, and
        // fixed for the session's life, which is why the choice lives at creation.
        property string mode: ""
        onAccepted: Mgr.newRoamSessionWithMode(targetLabel, roamCwdField.text, mode)
        onOpened: {
            roamCwdField.text = suggestedCwd
            roamDevBox.checked = roamNewChatDialog.mode === "dev"
            roamCwdField.selectAll()
            roamCwdField.forceActiveFocus()
        }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("Working directory (absolute path):") }
            Controls.TextField {
                id: roamCwdField
                Layout.fillWidth: true
                placeholderText: qsTr("e.g. /home/colin/projects/foo")
                onAccepted: roamNewChatDialog.accept()
            }
            Controls.CheckBox {
                id: roamDevBox
                text: qsTr("Dev session")
                // Assigned in onOpened, NOT bound to `mode`: the toggle writes `mode`,
                // so a binding here would re-enter its own signal.
                checked: false
                onToggled: roamNewChatDialog.mode = checked ? "dev" : ""
            }
        }
    }

    // Confirmation before deleting a project (its chats move to Unfiled).
    Controls.Dialog {
        id: deleteProjectConfirm
        title: qsTr("Delete project")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        function dialogOpen() {
            deleteProjectLabel.text = qsTr("Delete project \"%1\"? Its chats move to Unfiled.").arg(projectMenu.targetName)
            deleteProjectConfirm.open()
        }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                id: deleteProjectLabel
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
        }
        onAccepted: Mgr.deleteProject(projectMenu.targetId)
    }

    // Right-click actions on a recipe.
    Menu {
        // Comfortable outer margins: the stock popup padding sat the
        // first and last items almost flush with the border.
        leftPadding: Kirigami.Units.smallSpacing * 2
        rightPadding: Kirigami.Units.smallSpacing * 2
        topPadding: Kirigami.Units.smallSpacing
        bottomPadding: Kirigami.Units.smallSpacing
        id: recipeMenu
        property string targetId
        property string targetTitle
        MenuItem {
            text: qsTr("Start session")
            icon.name: "media-playback-start"
            onTriggered: Mgr.runRecipe(recipeMenu.targetId)
        }
        MenuItem {
            text: qsTr("Schedule…")
            icon.name: "appointment-new"
            onTriggered: {
                scheduleDialog.recipeId = recipeMenu.targetId
                scheduleDialog.recipeTitle = recipeMenu.targetTitle
                scheduleDialog.open()
            }
        }
        MenuItem {
            text: qsTr("Unschedule")
            icon.name: "edit-delete"
            onTriggered: Mgr.scheduleRecipe(recipeMenu.targetId, "")
        }
        MenuSeparator {}
        MenuItem {
            text: qsTr("Delete")
            icon.name: "edit-delete"
            onTriggered: deleteRecipeConfirm.dialogOpen()
        }
    }

    // Schedule a recipe with a cron expression (6-field, second minute hour day
    // month weekday). Blank unschedules.
    Controls.Dialog {
        id: scheduleDialog
        property string recipeId
        property string recipeTitle
        title: qsTr("Schedule \"%1\"").arg(recipeTitle)
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        onOpened: Qt.callLater(function() { scheduleCronField.forceActiveFocus() })
        onAccepted: Mgr.scheduleRecipe(scheduleDialog.recipeId, scheduleCronField.text.trim())
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("Cron expression (6-field: sec min hour day month weekday):") }
            Controls.TextField {
                id: scheduleCronField
                Layout.fillWidth: true
                placeholderText: qsTr("e.g. 0 9 * * * *")
            }
        }
    }

    // Confirmation before deleting a recipe (its schedule, if any, stops working).
    Controls.Dialog {
        id: deleteRecipeConfirm
        title: qsTr("Delete recipe")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        function dialogOpen() {
            deleteRecipeLabel.text = qsTr("Delete recipe \"%1\"? Its schedule (if any) stops working.").arg(recipeMenu.targetTitle)
            deleteRecipeConfirm.open()
        }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                id: deleteRecipeLabel
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
        }
        onAccepted: Mgr.deleteRecipe(recipeMenu.targetId)
    }

    // Reuse the connect/rename-style dialog: a small modal prompt for the new title.
    Controls.Dialog {
        id: renameDialog
        property string sessionId
        property string sessionName
        title: qsTr("Rename session")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        onOpened: {
            renameField.text = renameDialog.sessionName
            // The close-item dialog sets focus explicitly and that is the only one
            // that behaved: a popup's field does not take focus by itself.
            Qt.callLater(function() { renameField.forceActiveFocus() })
        }
        onAccepted: Mgr.renameSession(renameDialog.sessionId, renameField.text)
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label { text: qsTr("New name:") }
            Controls.TextField {
                id: renameField
                Layout.fillWidth: true
            }
        }
    }

    // Confirmation before an irreversible delete.
    Controls.Dialog {
        id: deleteConfirm
        title: qsTr("Delete session")
        modal: true
        standardButtons: Controls.Dialog.Ok | Controls.Dialog.Cancel
        function dialogOpen() {
            deleteLabel.text = qsTr("Delete \"%1\" permanently? This cannot be undone.").arg(sessionMenu.targetTitle)
            deleteConfirm.open()
        }
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                id: deleteLabel
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
        }
        onAccepted: Mgr.deleteSession(sessionMenu.targetSessionId)
    }

    PermissionDialog {
        id: permissionDialog
    }

    FormDialog {
        id: formDialog
    }

    TurnLogDialog {
        id: turnLogDialog
    }

    onClosing: {
        if (Mgr.online)
            Mgr.disconnect()
    }
}
