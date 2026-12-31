import QtQuick
import QtQuick.Controls
import QtQuick.Controls as Controls
import QtQuick.Layouts
import Grouse 1.0
import org.kde.kirigami as Kirigami

Kirigami.Page {
    id: page

    /// The per-chat panel (context, tools, activity), open/closed. It lives INSIDE this
    /// page, in the band between the header and the composer, so those two bars can run the
    /// chat's full width: they are about the conversation, not about a column of it.
    property bool sidePanelOpen: false
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true

    /// The core's dial-time card pins, refreshed when the manager dialog OPENS —
    /// never as a binding on an invokable (QML evaluates that once, at startup).
    property var roamPinRows: []
    /// Empty = every peer for callers that request the complete list; a label = that
    /// endpoint's menu entry, so the dialog edits only its card pin.
    property string roamPinPeer: ""
    readonly property var shownRoamPinRows: {
        const all = roamPinRows || []
        if (roamPinPeer.length === 0)
            return all
        const out = []
        for (let i = 0; i < all.length; i++)
            if (all[i].peer === roamPinPeer)
                out.push(all[i])
        return out
    }

    /// Clear is destructive, so its confirmation lives with the window's other dialogs;
    /// the panel asks here and main.qml answers.
    signal clearRequested()

    /// The tools pill and the context donut both open this panel, onto their own section.
    function toggleToolsPanel() {
        page.sidePanelOpen = !page.sidePanelOpen
        if (page.sidePanelOpen)
            sidePanel.focusSection(1)
    }
    function showContextPanel() {
        page.sidePanelOpen = true
        sidePanel.focusSection(0)
    }

    // One choke point for links out of a chat bubble. Mgr.linkAllowed() is the
    // SAME allowlist the markdown renderer uses to drop disallowed hrefs, so a
    // server that smuggles file:/javascript:/custom: into a link cannot open
    // anything — through RichText here or through the rendered HTML.
    function openLink(link) {
        if (Mgr.linkAllowed(link))
            Qt.openUrlExternally(link)
    }

    function refreshRoamPins() {
        roamPinRows = Mgr.roamCardPins()
    }
    function openRoamPins(peer) {
        roamPinPeer = peer || ""
        refreshRoamPins()
        roamPinDialog.open()
    }

    // A fenced code block inside a message row. A RichText TextEdit wraps
    // everything, so a long line disappeared under a scrollless bubble: the
    // chunk flicks horizontally here instead, and `pre` keeps the whitespace
    // (or every indent inside RichText would collapse). The highlight colors
    // come from Theme.semantic.*.code, chosen for the current color scheme,
    // because the C++ highlighter cannot see the palette.
    component CodeFence: Rectangle {
        id: fence
        property string lang: ""
        property string code: ""
        // A tint of the TEXT colour, not `Kirigami.Theme.view`: the app's palette is
        // custom, so `view` fell back to the platform's light view background and
        // the pane rendered white inside a dark bubble — tan code on white. A tint
        // composites over whatever the bubble is, in either scheme, and stays
        // readable against `textColor` by construction.
        color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                       Kirigami.Theme.textColor.b, 0.07)
        border.color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                    : Kirigami.Theme.disabledTextColor
        radius: Theme.radius.sm
        clip: true
        // The bars are OVERLAYS: they are drawn on top of the viewport, so a code
        // pane whose content exactly fit its height had its last line under the
        // horizontal bar (it clipped the text). Reserve the bar's height inside the
        // scrollable content — the pane grows by it, and at the end of the scroll
        // the last line sits above the bar instead of behind it. Narrow content
        // keeps just the small breathing gap.
        readonly property bool needsHBar: scroller.contentWidth > scroller.width
        readonly property int hbarGutter: needsHBar ? Theme.spacing.s5 : Theme.spacing.half
        // Bounds the pane: long chunks scroll instead of stretching bubbles
        // into a page of their own. The header sits outside that cap.
        implicitHeight: fenceHeader.implicitHeight + Theme.spacing.s2
                        + Math.min(scroller.contentHeight + Theme.spacing.s2, 400)

        // Language label and copy control own their own row, so the button never
        // floats on top of the first line of code.
        RowLayout {
            id: fenceHeader
            anchors.top: parent.top
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.topMargin: Theme.spacing.s1
            anchors.leftMargin: Theme.spacing.s2
            anchors.rightMargin: Theme.spacing.s1
            spacing: Theme.spacing.s2
            Controls.Label {
                text: fence.lang.length > 0 ? fence.lang : qsTr("code")
                color: Kirigami.Theme.disabledTextColor
                opacity: 0.85
                font.pixelSize: Math.max(9, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.72))
                font.weight: Font.DemiBold
                renderType: Text.NativeRendering
            }
            Item { Layout.fillWidth: true }
            Controls.ToolButton {
                id: copyBtn
                display: Controls.AbstractButton.IconOnly
                icon.source: "edit-copy"
                implicitWidth: Theme.spacing.s5
                implicitHeight: Theme.spacing.s5
                ToolTip.visible: hovered
                ToolTip.text: copiedTimer.wasCopied ? qsTr("Copied") : qsTr("Copy")
                Accessible.name: qsTr("Copy code")
                onClicked: {
                    Mgr.copyToClipboard(fence.code)
                    copiedTimer.wasCopied = true
                    copiedTimer.restart()
                }
                Timer {
                    id: copiedTimer
                    property bool wasCopied: false
                    interval: 2000
                }
            }
        }
        Flickable {
            id: scroller
            anchors.top: fenceHeader.bottom
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            // Horizontal is the reason this component exists; vertical appears
            // for the 400.dp-capped tall chunks.
            // Assigned bars are not positioned for you: without the anchors the
            // horizontal one sat at the TOP of the code block and the vertical one on
            // its LEFT edge.
            ScrollBar.horizontal: Controls.ScrollBar {
                policy: Controls.ScrollBar.AsNeeded
                anchors.bottom: parent.bottom
            }
            ScrollBar.vertical: Controls.ScrollBar {
                policy: Controls.ScrollBar.AsNeeded
                anchors.right: parent.right
            }
            contentWidth: codeText.contentWidth + Theme.spacing.s4
            contentHeight: codeText.contentHeight + Theme.spacing.s1 + fence.hbarGutter
            TextEdit {
                id: codeText
                text: Mgr.highlightCode(fence.code, fence.lang,
                                        page.highlightPalette().keyword,
                                        page.highlightPalette().string,
                                        page.highlightPalette().comment,
                                        page.highlightPalette().number)
                textFormat: Text.RichText
                font.family: "monospace"
                font.pixelSize: Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82)
                x: Theme.spacing.s2
                y: Theme.spacing.s1
                width: Math.max(scroller.width - Theme.spacing.s4, contentWidth)
                wrapMode: TextEdit.NoWrap
                readOnly: true
                selectByMouse: true
                persistentSelection: true
                cursorVisible: false
                color: Kirigami.Theme.textColor
                selectionColor: Kirigami.Theme.highlightColor
                selectedTextColor: Kirigami.Theme.highlightedTextColor
                renderType: Text.NativeRendering
            }
        }
    }

    // The palette half of the highlighter (tokens.json semantic.code; the
    // C++ side only accepts colors from a call). Keyed on the TEXT colour's
    // lightness rather than `colorScheme`: this app runs on a custom palette, and
    // a scheme value that disagreed with it painted the light token colors into a
    // dark pane. Read per render because the scheme can follow the system.
    function highlightPalette() {
        return Kirigami.Theme.textColor.hsvValue > 0.5
            ? Theme.semantic.dark.code
            : Theme.semantic.light.code
    }

    // The blocks form of a finalized message that carries fenced code: prose
    // chunks stay RichText TextEdits shaped like the surrounding bubble, code
    // chunks become CodeFence panes. Empty `blocks` keeps the row on the
    // single-document RichText path, which is almost every message.
    component BlocksColumn: Column {
        id: blocksRoot
        property var blocks: []
        property bool userStyle: false // color the prose like the user bubble
        readonly property TextEdit editable: chunks.count > 0
            ? chunks.itemAt(0).item : null
        width: parent ? parent.width : 0
        Repeater {
            id: chunks
            model: blocksRoot.blocks
            Loader {
                width: blocksRoot.width
                sourceComponent: modelData.type === "code" ? codeComp : proseComp
                Component {
                    id: codeComp
                    CodeFence {
                        width: blocksRoot.width
                        lang: modelData.lang
                        code: modelData.code
                    }
                }
                Component {
                    id: proseComp
                    TextEdit {
                        text: modelData.html
                        textFormat: Text.RichText
                        width: blocksRoot.width
                        wrapMode: TextEdit.Wrap
                        readOnly: true
                        selectByMouse: true
                        persistentSelection: true
                        cursorVisible: false
                        color: blocksRoot.userStyle
                               ? Kirigami.Theme.highlightedTextColor
                               : Kirigami.Theme.textColor
                        selectionColor: Kirigami.Theme.highlightColor
                        selectedTextColor: Kirigami.Theme.highlightedTextColor
                        renderType: Text.NativeRendering
                        onLinkActivated: page.openLink(link)
                    }
                }
            }
        }
    }

    // Debug: the core's turn state beside the working indicator, so a turn that
    // looks stuck says whose fault it is (Android parity). Polled only while the
    // debug switch is on — it is internal state, not chat.
    property string turnDiagText: ""
    Timer {
        interval: 1000
        repeat: true
        running: Mgr.debugTools && Mgr.prompting
        onTriggered: page.turnDiagText = Mgr.turnDiag(Mgr.currentSessionId)
        onRunningChanged: if (!running) page.turnDiagText = ""
    }

    function findOption(id) {
        for (var i = 0; i < Mgr.config.length; i++) {
            if (Mgr.config[i].id === id) return Mgr.config[i]
        }
        return null
    }
    function indexOf(list, value) {
        for (var i = 0; i < list.length; i++)
            if (list[i].value === value) return i
        return -1
    }
    // Configured-only filtering lives in Manager so the chat strip, landing page
    // and recipe editor apply one rule (see filterConfiguredProviders).
    function rebuildSelectors() {
        const p = page.findOption("provider")
        providerChoices = page.gooseSupported
            ? Mgr.filterConfiguredProviders(p ? p.choices : [], p ? p.currentValue : "")
            : (p ? p.choices : [])
        providerIndex = page.indexOf(providerChoices, p ? p.currentValue : "")
        const m = page.findOption("model")
        modelChoices = m ? m.choices : []
        modelIndex = page.indexOf(modelChoices, m ? m.currentValue : "")
        // goose sends thinking_effort only for models that expose extended
        // thinking, so the picker hides itself whenever the option is absent
        // (an empty ComboBox would sit there suggesting a missing feature).
        const e = page.findOption("thinking_effort")
        effortChoices = e ? e.choices : []
        effortIndex = page.indexOf(effortChoices, e ? e.currentValue : "")
        // Only an explicit ACP kind makes a row a switch. In particular, an
        // unknown option with no choices must not become a boolean control.
        const booleans = []
        for (var i = 0; i < Mgr.config.length; i++) {
            if (Mgr.config[i].kind === "boolean")
                booleans.push(Mgr.config[i])
        }
        booleanOptions = booleans
    }

    // "Provider · model · effort" for the one button that replaced the combos. Names,
    // not ids: the strip is a readout, and both lists come from the same ConfigOption
    // the server sent.
    function choiceName(list, value) {
        for (var i = 0; i < list.length; i++)
            if (list[i].value === value) return list[i].name
        return value
    }
    function modelButtonText() {
        const p = page.findOption("provider")
        const m = page.findOption("model")
        const e = page.findOption("thinking_effort")
        const prov = p ? page.choiceName(page.providerChoices, p.currentValue) : ""
        const model = m ? page.choiceName(page.modelChoices, m.currentValue) : ""
        const effort = e && e.currentValue.length > 0
                       ? page.choiceName(page.effortChoices, e.currentValue) : ""
        if (model.length === 0) return prov.length > 0 ? prov : qsTr("Model")
        return (prov.length > 0 ? prov + " · " : "") + model
               + (effort.length > 0 ? " · " + effort : "")
    }

    // Images to a model that probably cannot read them: ask once per model (Android's
    // dialog, same wording). "Don't ask again" records the human answer in QSettings.
    Controls.Dialog {
        id: visionWarnDialog
        parent: Overlay.overlay
        title: qsTr("This model may not take images")
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape
        width: Math.min(460, parent ? parent.width - 32 : 460)
        property bool remember: false
        onOpened: visionWarnDialog.remember = false
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: qsTr("%1 does not look like a vision model — sending a photo to one that cannot read it can hang the turn.").arg(page.currentModelValue())
            }
            Controls.CheckBox {
                text: qsTr("This model reads images — don't ask again")
                checked: visionWarnDialog.remember
                onToggled: visionWarnDialog.remember = checked
            }
        }
        footer: RowLayout {
            spacing: Kirigami.Units.smallSpacing
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Cancel")
                onClicked: {
                    visionWarnDialog.close()
                    page.pendingVisionSend = null
                }
            }
            Controls.Button {
                text: qsTr("Send anyway")
                onClicked: {
                    if (visionWarnDialog.remember)
                        Mgr.allowImagesForModel(page.currentModelValue())
                    const p = page.pendingVisionSend
                    page.pendingVisionSend = null
                    visionWarnDialog.close()
                    if (p) page.commitSend(p.text, p.files)
                }
            }
        }
    }

    ArtifactsDialog {
        id: artifactsDialog
        parent: Overlay.overlay
    }

    ModelPickerDialog {
        id: modelPicker
        parent: Overlay.overlay
        heading: qsTr("Model for this chat")
        providerChoices: page.providerChoices
        modelChoices: page.modelChoices
        liveModels: Mgr.supportedModels
        effortChoices: page.effortChoices
        booleanOptions: page.booleanOptions
        currentProvider: { const o = page.findOption("provider"); return o ? o.currentValue : "" }
        currentModel: { const o = page.findOption("model"); return o ? o.currentValue : "" }
        currentEffort: { const o = page.findOption("thinking_effort"); return o ? o.currentValue : "" }
        onProviderPicked: (value) => Mgr.setConfigOption("provider", value)
        onModelPicked: (value) => Mgr.setConfigOption("model", value)
        onEffortPicked: (value) => Mgr.setConfigOption("thinking_effort", value)
        onBooleanPicked: (id, value) => Mgr.setConfigOption(id, value)
    }

    property var pendingFiles: []
    property var slashMatches: []
    // Highlighted row of the autocomplete popup, so the list is reachable without
    // the mouse (Down/Up move it, Enter/Tab complete).
    property int slashIndex: 0

    /// The current session's MCP-App dock: { top, bottom, topRatio, bottomRatio }.
    /// Referencing currentSessionId keeps the binding correct when the chat switches.
    readonly property var pins: { Mgr.currentSessionId; return Mgr.pinnedApps }

    // Pretty names for the autonomy-mode values the mode pill cycles through.
    function modePrettyName(v) {
        if (v === "auto") return "Auto"
        if (v === "approve") return "Manual"
        if (v === "smart_approve") return "Smart"
        if (v === "chat") return "None"
        const words = String(v).split("_").join(" ").split(" ")
        for (let i = 0; i < words.length; i++)
            words[i] = words[i].charAt(0).toUpperCase() + words[i].substring(1)
        return words.join(" ")
    }
    function currentMode() {
        const o = page.findOption("mode")
        return o ? o.currentValue : ""
    }
    function modeChoices() {
        const o = page.findOption("mode")
        return o ? o.choices : []
    }

    // Compact token-count formatting, human-first: 4200 -> "4.2k",
    // 128000 -> "128k", 1048576 -> "1M" (a bare "1049k" is unreadable next to
    // the "40.3k" it is paired with).
    function fmtK(n) {
        if (n >= 1000000) {
            const m = n / 1000000
            const ms = m >= 10 ? String(Math.round(m)) : String(Math.round(m * 10) / 10)
            return ms + "M"
        }
        if (n >= 1000) {
            const v = n / 1000
            const s = v >= 100 ? String(Math.round(v)) : String(Math.round(v * 10) / 10)
            return s + "k"
        }
        return String(n)
    }
    function contextPercent() {
        if (Mgr.contextSize <= 0) return 0
        const p = Mgr.contextUsed * 100 / Mgr.contextSize
        // One decimal below 10% so a nearly-empty window still reads as
        // progress ("3.8%"), whole numbers above it ("42%").
        return p < 10 ? Math.round(p * 10) / 10 : Math.round(p)
    }
    function formatContext() {
        return page.fmtK(Mgr.contextUsed) + " / " + page.fmtK(Mgr.contextSize) + " · " + page.contextPercent() + "%"
    }

    // Slash-command autocomplete candidates: "/" + prefix, no space yet, and
    // only commands the current session actually accepts.
    function slashCandidates() {
        const t = chatInput ? chatInput.text : ""
        if (!Mgr.online || t.length < 2 || !t.startsWith("/") || t.indexOf(" ") >= 0)
            return []
        const prefix = t.substring(1).toLowerCase()
        const all = Mgr.availableCommands ? Mgr.availableCommands : []
        const out = []
        for (let i = 0; i < all.length && out.length < 6; i++) {
            const cmd = all[i]
            const name = String(cmd && cmd.name ? cmd.name : cmd)
            if (name.toLowerCase().startsWith(prefix))
                out.push({ name: name, description: String(cmd.description || ""), hint: String(cmd.hint || "") })
        }
        return out
    }
    function updateSlashPopup() {
        page.slashMatches = page.slashCandidates()
        page.slashIndex = 0
        if (page.slashMatches.length > 0)
            slashPopup.open()
        else
            slashPopup.close()
    }
    function pickSlashCommand(cmd) {
        const name = cmd && cmd.name ? String(cmd.name) : String(cmd)
        page.slashIndex = 0
        chatInput.text = "/" + name + " "
        chatInput.cursorPosition = chatInput.text.length
        chatInput.focus = true
        page.slashMatches = []
        slashPopup.close()
    }
    function removePendingFile(i) {
        const arr = page.pendingFiles.slice()
        arr.splice(i, 1)
        page.pendingFiles = arr
    }
    // Append attachments, ignoring duplicates. Returns whether anything was added, so a
    // paste that carried nothing attachable can fall through to the TextArea's own text
    // paste instead of being swallowed.
    function addPendingFiles(files) {
        const added = []
        for (let i = 0; i < files.length; i++) {
            const path = files[i]
            // Plain ACP still has image blocks, but non-image uploads and the
            // Goose attachment picker are not portable. Keep text paste and
            // already-present standard ACP images usable.
            if (!page.gooseSupported && !page.isImageFile(path))
                continue
            if (page.pendingFiles.indexOf(path) < 0)
                added.push(path)
        }
        if (added.length === 0)
            return false
        page.pendingFiles = page.pendingFiles.concat(added)
        return true
    }
    function isImageFile(path) {
        const e = String(path).toLowerCase().split(".").pop()
        return ["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg"].indexOf(e) >= 0
    }
    function fileBaseName(path) {
        const parts = String(path).split("/")
        return parts[parts.length - 1]
    }

    property var providerChoices: []
    property int providerIndex: -1
    property var modelChoices: []
    property int modelIndex: -1
    // Extended-thinking effort ("off"/"low"/…), only present on models that
    // expose it — the picker hides itself when the list is empty.
    property var effortChoices: []
    property int effortIndex: -1
    property var booleanOptions: []

    // A steer needs a live run id on the wire — that is what the server
    // validates against — so it is only offered while this chat's turn runs.
    // Steering carries text only, so a queued message with an attachment can
    // never be promoted; it keeps waiting instead.
    readonly property bool canSteer: page.gooseSupported && Mgr.prompting && Mgr.activeRunId.length > 0
    // Queued-card ids that have already been shown, so a republish of the queue does not
    // replay the slide for cards that are already on screen (see the repeater delegate).
    property var queuedSeen: ({})

    property string hintText: Mgr.online ? "" : qsTr("Choose a session on the left, or start a new chat, then enter a message below.")

    // One keystroke back to the composer. Opening a chat from the sidebar leaves the
    // keyboard in the list, so typing did nothing until the box was clicked (the app
    // had exactly one Shortcut — the image viewer's Escape).
    Shortcut {
        sequence: "Ctrl+L"
        onActivated: chatInput.forceActiveFocus()
    }

    /// A status that reports a failure rather than a state: the core prefixes its
    /// connection and open failures, and those must not wear the disabled grey.
    function isErrorStatus() {
        const s = Mgr.status
        return s.startsWith("error") || s.startsWith("connect failed")
            || s.startsWith("couldn't") || s.startsWith("failed")
    }

    // True while startup is actively connecting / loading a chat. Drives the
    // empty-state spinner; there is nothing to show yet, so say what we're doing.
    function startingUp() {
        const s = Mgr.status
        return s.startsWith("connecting") || s.startsWith("connected") || s === "loading…"
    }
    function busyLabel() {
        const s = Mgr.status
        if (s.startsWith("connecting") || s.startsWith("connected")) return qsTr("Connecting…")
        if (s === "loading…") return qsTr("Loading chat…")
        return ""
    }
    // Why a parked message has not gone out yet — the same three cases Android
    // shows, so the two clients never disagree about what "queued" means.
    function queuedNote(attachments, steering) {
        if (steering === true) return qsTr("Steering the running turn — this card goes when the text lands")
        if (!Mgr.online) return qsTr("Not connected — sends when it reconnects")
        if (attachments > 0) return qsTr("With attachment — sends when this turn ends")
        return qsTr("Sends when this turn ends")
    }

    /// The parked-card tints, named once. They are ALPHAS over the platform text
    /// colour so the card follows the colour scheme; the tokens' `semantic.*` pairs are
    /// fixed hexes per scheme and, as GrouseTheme notes, no surface consumes them yet.
    /// Geometry does use the tokens where one exists (radius, padding).
    readonly property real queuedCardFillAlpha: 0.06
    readonly property real queuedCardBorderAlpha: 0.16
    readonly property real queuedBadgeFillAlpha: 0.18

    // Per-conversation scroll memory (sessionId -> distance from the end): lets a
    // user leave a chat scrolled up, switch away, and return to the same spot. A
    // distance rather than contentY because the core fills history in pages, so
    // the same reading position is a different absolute offset on every open.
    // First open of a chat in this app session starts at the bottom instead.
    property var scrollMem: ({})
    // The session's last-activity stamp as it was when we LEFT it (sessionId -> stamp).
    // A reopen compares it against the server's current one: something arrived while we
    // were away, so land on the newest message instead of restoring an old reading
    // position that predates it. Reopening a chat with nothing new still restores.
    property var seenStamp: ({})
    property string scrollSession: ""
    // One draft per chat, keyed by session id. The composer outlives
    // `currentSessionId`, so without this a line typed in A was still in the box
    // after opening B — and Enter delivered it to B (2026-11-30 audit). Staged
    // files ride the same map: sending a file into the wrong chat is worse.
    property var draftText: ({})
    property var draftFiles: ({})
    property bool pendingRestore: false
    property bool pendingFirstScroll: false
    property int scrollApplyAttempts: 0
    // The CORE owns the transcript window (docs/TRANSCRIPT_MODEL.md): it paints
    // the newest items and, on `Mgr.loadOlder()`, emits older ones to prepend.
    // The viewport is held across that by a ROW ID (page.topRowId), not by an
    // index: an index only means something against one particular layout.
    property bool loadingOlder: false
    // Whether the view follows the end of the transcript: new rows, a streaming
    // reply and viewport resizes keep it at the bottom while true; a reader who
    // scrolls up turns it off, and reaching the bottom again turns it on.
    //
    // The state is read from the POSITION (contentY vs contentHeight - height),
    // never from Flickable.atYEnd: atYEnd is only refreshed when contentY moves,
    // so a contentHeight change leaves it stale (true while the view is actually
    // short of the end, or false after it landed). The pin then toggled on and off
    // every layout pass and fought the wheel (2026-12-19). It was a remembered
    // flag before that, which the wheel never updated (the wheel does not set
    // `moving`). The position cannot desync from itself.
    property bool pinnedToEnd: true

    /// The end of the scrollable range. contentHeight is the Column's height —
    /// the exact sum of the row SHELLS — so this is never an estimate.
    function maxScrollY() {
        return Math.max(0, list.contentHeight - list.height)
    }
    /// The shell Item for a model row. Every row exists (the Repeater creates
    /// them all), so there is no realization/estimate step.
    function rowItem(i) {
        return rowRepeater.itemAt(i)
    }
    /// True when the viewport is resting at (or past) the end. Same arithmetic
    /// the pin uses; never Flickable.atYEnd (see pinnedToEnd above).
    function atEndNow() {
        return list.contentHeight <= list.height + 1
            || list.contentY >= maxScrollY() - 1
    }
    /// Binding form of atEndNow for the jump-to-bottom arrow.
    readonly property bool atEndOfList: list.contentHeight <= list.height + 1
        || list.contentY >= Math.max(0, list.contentHeight - list.height) - 1

    /// Record where the reader is; growth re-pins only while this says "at the end".
    /// The item id of the row under the viewport's top edge, and how many pixels
    /// into it the viewport starts. A page that lands later re-anchors on BOTH,
    /// never on an index: an index only means something against one layout.
    property string topRowId: ""
    property real topRowOffset: 0

    // ---- row bodies: built on demand, heights remembered -------------------
    // Shells are cheap; the bubble inside each shell (markdown, tables, code,
    // images) is built by a Loader only while the row is in or near the
    // viewport. Heights are remembered per row id: a row that leaves keeps the
    // height it last measured, so the layout does not move on its own and a
    // returning row does not re-wrap to a new estimate.
    property var rowHeights: ({})
    // A row not measured yet is budgeted a roughly-screen-tall slot: a small
    // fallback let an 18-row chat's fallback layout put twelve rows in the
    // viewport + preload window, and every one built its bubble before the
    // measured layout pulled them back out (1.3s of work for two visible rows).
    // 600 leaves 3-4 rows there. `rowPreload` is the band kept warm on each side
    // once a row's real height is known.
    readonly property real rowFallbackHeight: 600
    readonly property int rowPreload: 800
    function rowHeightFor(id) {
        if (id && id.length > 0
                && Object.prototype.hasOwnProperty.call(page.rowHeights, id))
            return page.rowHeights[id]
        return page.rowFallbackHeight
    }
    function rememberRowHeight(id, h) {
        if (!id || id.length === 0 || !(h > 0))
            return
        page.rowHeights[id] = h
    }
    /// A row's shell height changed by `d` (its body loaded, streamed, decoded an
    /// image or collapsed). Keep the viewport on what the reader is looking at:
    /// at the end it stays at the end; scrolled up, a row ABOVE the viewport
    /// changing height would otherwise shove the visible rows (the Column moves
    /// the rows below it while contentY stays put). Rows below move nothing visible.
    function rowHeightShifted(shell, d) {
        page.layoutSettling = true
        layoutSettleTimer.restart()
        if (page.pendingFirstScroll || page.pendingRestore)
            return
        if (page.pinnedToEnd) {
            page.pinToEnd()
            return
        }
        // A row ABOVE the viewport changed height: shift contentY by the same
        // amount so the rows below it stay on screen. "Above" is measured against
        // the ANCHOR ROW's top (the anchor's shell y + the offset into it), not
        // against list.contentY: a batch of measurements runs before the Column
        // has repositioned the shells for the compensations already applied, so
        // contentY has moved while the shells' y have not — but the anchor's
        // shell has not moved either, which keeps the comparison in one frame.
        // The row that straddles the top edge (the anchor) is NOT compensated: a
        // reader is inside that row, so its own growth must not move them off it.
        const anchorAt = page.topRowId.length > 0
                ? Mgr.messageModel.rowForId(page.topRowId) : -1
        const anchorSh = anchorAt >= 0 ? page.rowItem(anchorAt) : null
        const vpTop = (anchorSh && anchorSh.rowKey === page.topRowId)
                ? anchorSh.y + page.topRowOffset : list.contentY
        const oldBottom = shell.y + shell.height - d
        if (oldBottom <= vpTop + 0.5) {
            // The anchor row is unchanged by this: skip the anchor re-read
            // while the shells still hold the pre-shift positions.
            page.adjustingScroll = true
            list.contentY = Math.max(0, list.contentY + d)
            page.adjustingScroll = false
        }
    }
    // Set while a programmatic contentY nudge is compensating a height change;
    // onContentYChanged skips the synchronous anchor read (shells still hold the
    // pre-shift positions).
    property bool adjustingScroll: false
    // True for a short window after any row height change: the Column repositions
    // the shells on its next polish, so until then the shells' y and contentY do
    // not agree. Reading the anchor there would take a stale row/offset and
    // poison the next compensation.
    property bool layoutSettling: false
    Timer {
        id: layoutSettleTimer
        interval: 30
        repeat: false
        onTriggered: {
            page.layoutSettling = false
            if (!page.pendingFirstScroll && !page.pendingRestore)
                page.updateTopAnchor()
        }
    }
    /// The row under the viewport's top edge, from the shells' own y positions
    /// (binary search: they are laid out top to bottom in order).
    function topVisibleRow() {
        const n = Mgr.messageModel.count
        var lo = 0
        var hi = n - 1
        var ans = -1
        while (lo <= hi) {
            const mid = (lo + hi) >> 1
            const sh = page.rowItem(mid)
            if (!sh)
                return ans
            if (sh.y + sh.height > list.contentY + 0.5) {
                ans = mid
                hi = mid - 1
            } else {
                lo = mid + 1
            }
        }
        return ans
    }
    function updateTopAnchor() {
        if (Mgr.messageModel.count === 0 || list.height <= 0)
            return
        const idx = page.topVisibleRow()
        if (idx < 0)
            return
        const sh = page.rowItem(idx)
        page.topRowId = Mgr.messageModel.idAt(idx)
        page.topRowOffset = sh ? Math.max(0, list.contentY - sh.y) : 0
    }

    // A chat switch is waiting for the newest transcript paint before restoring
    // its reading position — never anchor into the previous chat's rows. The
    // timer resolves an open that never paints (wire down): scrolling still
    // works, it just falls back to the end.
    property bool awaitingTranscriptPaint: false
    // While a session switch is landing (first scroll or restore), row bodies stay
    // unbuilt: the shells' fallback heights position the landing, and only the
    // rows around it get their bubbles. Without this the view sits at contentY
    // 0 for a frame and builds the TOP rows' bubbles, only to throw them away
    // when the pin jumps to the end (an 18-row chat's open stalled on both ends).
    property bool bodiesEnabled: true

    function setFollowEnd(on) {
        if (pinnedToEnd === on)
            return
        pinnedToEnd = on
        Mgr.timingMark("follow " + (on ? "on" : "off")
                       + " y=" + Math.round(list.contentY) + "/"
                       + Math.round(maxScrollY())
                       + " moving=" + list.moving + " dragging=" + list.dragging)
    }

    /// True while a USER gesture is moving the viewport: the Flickable's own
    /// drag/flick/wheel animation (`moving`/`dragging`/`flicking`) or a drag on
    /// the scrollbar. Programmatic pins and layout corrections do not count — a
    /// layout correction once read as a scroll-away and turned the follow off for
    /// good on the first frame after a chat landed.
    function userScrolling() {
        return list.moving || list.dragging || list.flicking || listScrollBar.pressed
    }
    /// A user gesture settled: follow iff its end position is the end of the
    /// transcript (Android's settle rule). Growth is never allowed to fight the
    /// gesture; only this decides where the reader ended up.
    function settleUserScroll() {
        if (page.pendingFirstScroll || page.pendingRestore)
            return
        page.setFollowEnd(page.atEndNow())
        if (page.pinnedToEnd)
            page.pinToEnd()
    }

    Timer {
        id: paintWaitTimer
        interval: 2000
        repeat: false
        onTriggered: {
            if (!page.awaitingTranscriptPaint)
                return
            page.awaitingTranscriptPaint = false
            if (page.pendingFirstScroll || page.pendingRestore) {
                page.applySessionScroll()
            } else {
                page.bodiesEnabled = true
                if (page.pinnedToEnd)
                    page.pinToEnd()
            }
        }
    }
    // The landing position is applied on a timer, not in a callLater chain: a
    // model reset (a chat switch) rebuilds the delegates, and that happens on a
    // later event-loop pass than the rows landing. Timer retries give the frame
    // a chance to run until the row shells exist (bounded by scrollWaitDeadline).
    Timer {
        id: scrollApplyTimer
        interval: 8
        repeat: false
        onTriggered: page.applySessionScrollNow()
    }
    // Shared-file downloads, keyed by the OWNING session's display id AND the
    // server-side path — both come from the core's `FileEvent` now. A path alone
    // crossed wires: two chats (or two peers) fetching `/srv/report.pdf` shared
    // one progress card and the last event painted the wrong chat. `{state,
    // received, total, localPath, failure}`; absent means idle. A reopened chat
    // starts empty on purpose: the core's cache is the record, and the first tap
    // reports `saved` instantly.
    property var fileDownloads: ({})
    function fileKey(sessionId, path) {
        return Mgr.fileCardKey(sessionId || "", path || "")
    }
    function fileState(path) {
        return page.fileDownloads[fileKey(Mgr.currentSessionId, path)] || ({})
    }
    function fileCardInfo(path, name, mime, bytes) {
        // One source for icon/kind/size formatting (the same helper the composer
        // chips use), so a server file reads like any other file.
        return Mgr.serverFileCard(name || path, mime || "", bytes || 0)
    }
    // An image a reply shares paints as the picture, not as a chip describing one.
    // A raster allowlist rather than `image/*`: QML has no SVG loader wired here, so
    // accepting SVG would paint an empty frame. `bytes <= 0` means the server did not
    // report a size — not a reason to hide an image; only a KNOWN-too-large one is.
    // Duplicated in the Android client (Files.kt `isInlineImage`); change one, change
    // the other (docs/PARITY.md `ui.fileInlineImage`).
    readonly property var inlineImageMimes: [
        "image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp", "image/bmp",
        "image/heic", "image/heif", "image/avif"
    ]
    readonly property var inlineImageExts: [
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "avif"
    ]
    readonly property real inlineImageMaxBytes: 8 * 1024 * 1024
    function inlineImage(mime, name, bytes) {
        if (Number(bytes || 0) > page.inlineImageMaxBytes)
            return false
        const m = String(mime || "").toLowerCase().split(";")[0].trim()
        if (m.length > 0)
            return page.inlineImageMimes.indexOf(m) >= 0
        const parts = String(name || "").toLowerCase().split(".")
        const ext = parts.length > 1 ? parts[parts.length - 1] : ""
        return page.inlineImageExts.indexOf(ext) >= 0
    }
    function downloadFile(row, path, name, mime, sha) {
        // ItemKind::File references use grouse-tools' fetch RPC. ACP image
        // blocks are rendered separately from model.images and are untouched.
        if (!page.gooseSupported) return
        const owner = Mgr.currentSessionId
        // Capture the owner at the TAP: a switch mid-download must not re-key the
        // card, and the event the core sends carries this same display id.
        page.fileDownloads[fileKey(owner, path)] = {
            state: "downloading", received: 0, total: 0
        }
        page.fileDownloads = Object.assign({}, page.fileDownloads)
        Mgr.fetchFile(owner, path, name, mime, sha || "")
    }

    Connections {
        target: Mgr
        function onConfigChanged() { page.rebuildSelectors() }
        function onProvidersChanged() { page.rebuildSelectors() }
        function onCurrentSessionChanged() { page.handleSessionSwitch(); page.updateSlashPopup() }
        function onMessagesChanged() {
            page.keepScrolled()
            page.applySessionScroll()
        }
        function onTranscriptPainted() {
            // The model now holds the transcript the session switch asked for.
            page.awaitingTranscriptPaint = false
            paintWaitTimer.stop()
            if (page.pendingFirstScroll || page.pendingRestore)
                page.applySessionScroll()
            else if (page.pinnedToEnd)
                page.pinToEnd()
        }
        function onOlderRowsPrepended(n) {
            // A reader AT THE END stays at the end; a prepend above must not drag the
            // viewport n rows back into history.
            if (page.pinnedToEnd) {
                page.pinToEnd()
                page.loadingOlder = false
                return
            }
            // Rows were inserted at the TOP. Every shell's height is known at once
            // (unmeasured rows use the fallback the shell itself binds to), so the
            // new rows occupy sum(heights) + n*spacing above the old first row:
            // shifting contentY by that keeps the anchor row at the same screen
            // position. The anchor row/offset are preserved by construction; the
            // Column repositions on its next polish, so keep the anchor read frozen
            // until then.
            var shift = 0
            for (var i = 0; i < n; ++i)
                shift += page.rowHeightFor(Mgr.messageModel.idAt(i)) + listColumn.spacing
            Mgr.timingMark("older page: " + n + " rows, holding " + page.topRowId)
            page.layoutSettling = true
            page.adjustingScroll = true
            list.contentY = Math.max(0, list.contentY + shift)
            page.adjustingScroll = false
            layoutSettleTimer.restart()
            page.loadingOlder = false
        }
        function onOnlineChanged() { page.keepScrolled(); page.updateSlashPopup() }
        // The core refuses a changed roam card before it dials. This is not a
        // transient status-line message: it needs a decision (clear + re-enroll
        // after checking the new card out of band, or leave the pin intact).
        function onRoamPinRefusalChanged() {
            if (Mgr.roamPinRefusal && Mgr.roamPinRefusal.message) {
                pinConfirm.text = ""
                pinRefusalDialog.open()
            }
        }
        function onPromptingChanged() { page.keepScrolled() }
        // The one-way push into the composer: a thread chat's opening line, an item
        // named from My Day, or "" when a new conversation starts (a draft belongs
        // to the chat it was typed in, and this field outlives `newChat()`).
        function onDraftRequested(text) {
            chatInput.text = text
            chatInput.cursorPosition = text.length
            chatInput.focus = true
            // Kept in the map too, so switching away and back does not lose it.
            page.draftText[Mgr.currentSessionId] = text
        }
        function onFileEvent(json) {
            var ev = null
            try { ev = JSON.parse(json) } catch (e) { return }
            if (!ev || !ev.path) return
            // Manager adds `key` from the event's session_id + path (and normalizes
            // an older raw peer id). The fallback only matters for an event that
            // predates that field; the row lookup uses the same helper either way.
            const key = ev.key || page.fileKey(ev.session_id || "", ev.path)
            var now = page.fileDownloads[key] || ({})
            var next = Object.assign({}, now)
            if (ev.Progress !== undefined) {
                next.state = "downloading"
                next.received = ev.Progress.received
                next.total = ev.Progress.total
            } else if (ev.Saved !== undefined) {
                next.state = "saved"
                next.localPath = ev.Saved.local_path
                next.received = ev.Saved.bytes
                next.total = ev.Saved.bytes
                next.failure = ""
            } else if (ev.Failed !== undefined) {
                next.state = "failed"
                next.failure = ev.Failed.message
            } else {
                return
            }
            page.fileDownloads[key] = next
            page.fileDownloads = Object.assign({}, page.fileDownloads)
        }
        // Entering a thread chat re-reads the task lists: the panel above the
        // transcript is this thread's rows, and they may have moved since My Day
        // was last opened (a briefing ran, work was handed over).
        function onCurrentThreadLabelChanged() {
            if (page.gooseSupported && Mgr.currentThreadLabel.length > 0)
                Mgr.refreshTasks()
        }
    }

    /// This thread's open items and handed-over work, filtered out of the My Day
    /// lists (the core fetches those over one deterministic tools/call; there is no
    /// second source and no per-thread query). The LIST is an argument, not a
    /// property name: looking a property up by string binds nothing, so the panel
    /// would stop updating the first time the lists changed.
    function threadRows(rows, label) {
        const out = []
        if (label.length === 0)
            return out
        // An issue chat's panel is its one item; an area chat's is every row filed there.
        const issue = label.indexOf("issue-") === 0
        for (let i = 0; i < rows.length; i++) {
            const hit = issue ? Mgr.issueLabel(rows[i].id || "") === label
                              : (rows[i].thread || "") === label
            if (hit)
                out.push(rows[i])
        }
        return out
    }

    // Keep the viewport at the end while the reader follows it. Called on every
    // model/progress change; the pin is arithmetic (contentHeight - height) and
    // exact, so there is no layout chain to wait for.
    function keepScrolled() {
        if (pinnedToEnd)
            page.pinToEnd()
    }

    function handleSessionSwitch() {
        const prev = scrollSession
        // Park the outgoing chat's draft under the id it was typed for, then put the
        // incoming chat's own back (the composer is one field for the whole app).
        if (prev.length > 0) {
            draftText[prev] = chatInput ? chatInput.text : ""
            draftFiles[prev] = page.pendingFiles
        }
        // Remember where the outgoing chat was scrolled before the model swaps — as
        // "at the end", or the row at the viewport's top edge plus the pixel offset
        // into it. And what the chat looked like, so the return can tell "still
        // where I left it" from "something arrived while I was gone".
        if (prev.length > 0) {
            if (page.pinnedToEnd)
                scrollMem[prev] = { atEnd: true }
            else if (page.topRowId.length > 0)
                scrollMem[prev] = { id: page.topRowId, offset: page.topRowOffset, atEnd: false }
            seenStamp[prev] = Mgr.sessionStamp(prev)
        }
        scrollSession = Mgr.currentSessionId
        if (scrollSession === prev)
            return      // a title/stamp refresh of the chat already on screen
        if (chatInput) {
            const parked = draftText[scrollSession] || ""
            chatInput.text = parked
            chatInput.cursorPosition = parked.length
            page.pendingFiles = draftFiles[scrollSession] || []
        }
        // Rebuild the provider/model pickers for the chat being opened. They were only
        // ever rebuilt on a config/providers event, so after a switch they kept showing
        // the PREVIOUS chat's picks until (and unless) this one's config arrived — and
        // the strip's visibility reads those lists.
        page.rebuildSelectors()
        pendingRestore = false
        pendingFirstScroll = false
        scrollApplyAttempts = 0
        scrollWaitDeadline = 0
        awaitingTranscriptPaint = false
        paintWaitTimer.stop()
        scrollApplyTimer.stop()
        page.rowHeights = ({})      // row ids can repeat across chats (@n live rows)
        page.topRowId = ""
        page.topRowOffset = 0
        if (scrollSession.length === 0) {
            bodiesEnabled = true
            return
        }
        // Hold the row bodies until the landing position is set (see bodiesEnabled).
        bodiesEnabled = false
        // "" means the server never lists this chat — a thread chat lives in the
        // assistant project, which session/list filters out — so there is nothing to
        // compare and the newest message is the only honest landing spot. That is also
        // what makes threads land on the note that was just written to them.
        Mgr.timingMark("switch -> " + scrollSession)
        const now = Mgr.sessionStamp(scrollSession)
        const before = seenStamp[scrollSession]
        const changed = now === "" || before === undefined || now !== before
        if (!changed && (scrollSession in scrollMem)) {
            pendingRestore = true
            pinnedToEnd = false
        } else {
            pendingFirstScroll = true
            pinnedToEnd = true
        }
        scrollWaitDeadline = Date.now() + 1500
        // The new transcript lands asynchronously (from the cache or the server);
        // restore / first-scroll wait for it rather than acting on the old rows.
        awaitingTranscriptPaint = true
        paintWaitTimer.restart()
    }

    // Scroll-back: ask the core for older items when the view nears the top.
    function maybeLoadOlder() {
        if (page.loadingOlder || !Mgr.itemHasOlder)
            return
        if (page.pendingFirstScroll || page.pendingRestore)
            return
        if (list.contentY > 160 || list.contentHeight <= list.height)
            return
        page.loadingOlder = true
        Mgr.loadOlder(40)
    }

    /// Put the view at the end: set contentY to contentHeight - height.
    /// contentHeight is the Column's exact height (rows laid out from y=0 by
    /// their real heights), so this subtraction lands on the newest row.
    ///
    /// `pendingFirstScroll` still exists: it gates scroll-back until the chat
    /// has landed on its newest row; it clears on the first pin that finds rows
    /// laid out and the view at the end.
    function pinToEnd() {
        if (!pinnedToEnd || list.height <= 0 || Mgr.messageModel.count === 0)
            return
        if (list.dragging)
            return      // the reader's own drag decides where the viewport is
        const target = page.maxScrollY()
        if (Math.abs(list.contentY - target) > 0.5)
            list.contentY = target
        if (page.pendingFirstScroll && !page.awaitingTranscriptPaint
                && list.contentHeight > 0 && page.atEndNow()) {
            page.pendingFirstScroll = false
            page.bodiesEnabled = true
            Mgr.timingMark("opened " + page.scrollSession + " at the end")
        }
    }

    property double scrollWaitDeadline: 0
    function applySessionScroll() {
        if (!pendingFirstScroll && !pendingRestore)
            return
        if (awaitingTranscriptPaint)
            return
        // Defer so the jump lands after the model update is laid out.
        scrollApplyTimer.restart()
    }
    function applySessionScrollNow() {
        if (!page.pendingFirstScroll && !page.pendingRestore)
            return
        if (page.awaitingTranscriptPaint)
            return
        if (Mgr.messageModel.count === 0) {
            // The window landed empty (a new chat, or a failed open): nothing
            // to restore; the next rows that arrive land at the end.
            page.pendingFirstScroll = false
            page.pendingRestore = false
            page.scrollApplyAttempts = 0
            page.bodiesEnabled = true
            page.setFollowEnd(true)
            return
        }
        // Wait for the Column to lay out the row shells: a model update (above
        // all a reset) lands a frame before the shells carry positions/heights.
        if (++page.scrollApplyAttempts < 4
            || (list.contentHeight <= 0 && Date.now() < page.scrollWaitDeadline)) {
            scrollApplyTimer.restart()
            return
        }
        if (page.pendingFirstScroll) {
            page.pinToEnd()
            // Even if the pin could not clear the flag yet (contentHeight still
            // growing), let the bodies around the landing measure so it can.
            if (page.pendingFirstScroll && list.contentHeight > 0)
                page.bodiesEnabled = true
            page.scrollApplyAttempts = 0
            return
        }
        if (page.pendingRestore) {
            const saved = page.scrollMem[page.scrollSession]
            if (!saved || saved.atEnd) {
                page.pendingRestore = false
                page.scrollApplyAttempts = 0
                page.bodiesEnabled = true
                page.setFollowEnd(true)
                page.pinToEnd()
                return
            }
            const at = saved.id ? Mgr.messageModel.rowForId(saved.id) : -1
            const sh = at >= 0 ? page.rowItem(at) : null
            if (at < 0) {
                // The saved row is not in this window (the history page it was
                // on has not been loaded): the newest message is the only
                // honest landing spot.
                page.pendingRestore = false
                page.scrollApplyAttempts = 0
                page.bodiesEnabled = true
                page.setFollowEnd(true)
                page.pinToEnd()
                return
            }
            if (!sh) {
                if (Date.now() < page.scrollWaitDeadline) {
                    scrollApplyTimer.restart()
                    return
                }
                page.pendingRestore = false
                page.scrollApplyAttempts = 0
                page.bodiesEnabled = true
                page.setFollowEnd(true)
                page.pinToEnd()
                return
            }
            page.pendingRestore = false
            page.scrollApplyAttempts = 0
            // The anchor row is placed at the same offset from the viewport's
            // top edge it had when the reader left: exact independent of how
            // tall (or estimated) the rows above it are.
            list.contentY = Math.max(0, Math.min(page.maxScrollY(),
                                                 sh.y + saved.offset))
            // Read the anchor from the fallback layout BEFORE the bodies
            // around it load: the first measurement runs rowHeightShifted,
            // which must not compensate the anchor row itself (it would add
            // the row's own growth to the restored offset).
            page.updateTopAnchor()
            page.bodiesEnabled = true
            page.setFollowEnd(page.atEndNow())
        }
    }

    contentItem: ColumnLayout {
        id: pageColumn
        anchors.fill: parent
        spacing: 0

        // header row: title, status, and model selectors
        Rectangle {
            id: headerBar
            Layout.fillWidth: true
            implicitHeight: headerLayout.implicitHeight + Kirigami.Units.largeSpacing * 2
            color: Kirigami.Theme.alternateBackgroundColor

            Rectangle {
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                height: 1
                color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                     : Kirigami.Theme.disabledTextColor
            }

            RowLayout {
                id: headerLayout
                anchors.fill: parent
                anchors.margins: Kirigami.Units.largeSpacing
                spacing: Kirigami.Units.largeSpacing

                Column {
                    Layout.fillWidth: true
                    spacing: 2
                    Kirigami.Heading {
                        text: Mgr.currentSessionTitle
                        textFormat: Text.PlainText
                        level: 3
                        elide: Text.ElideRight
                        width: parent.width
                        font.weight: Font.DemiBold
                    }

// (the duplicate status under the chat title is gone; see the composer strip)
                }

                Controls.Label {
                    visible: Mgr.itemCached
                    text: qsTr("Cached copy · updating…")
                    elide: Text.ElideRight
                }

                // Re-fetch the conversation from the server. A turn that dropped
                // mid-stream can leave the local transcript partial, and there is
                // otherwise no way to force it to catch up (the core suppresses a
                // replay when its cache looks current). The core paints the cached
                // window provisionally and the full replay replaces it.
                //
                // A click FORCES the reload (grouse#18's two strengths, but surfaced
                // the way Android does it): the QUICK refresh is a freshness probe that
                // legitimately repaints nothing when the cache already matches the
                // server, so a button labelled "Reload" that silently did nothing read
                // as broken — the force path was hidden behind a long-press nobody
                // finds. `Mgr.refreshSession()` (Quick) remains for the automatic
                // paths; the escape hatch is now the obvious gesture.
                Controls.Button {
                    id: reloadPill
                    // session/load is ACP-standard but optional: a plain ACP
                    // endpoint may not advertise it (L0 portable foundation),
                    // so the reload escape hatch hides instead of failing.
                    visible: Mgr.currentSessionId.length > 0
                            && (Mgr.endpointCapabilities === undefined
                                || Mgr.endpointCapabilities.load_session === true)
                    icon.name: "view-refresh"
                    text: qsTr("Reload")
                    ToolTip.visible: hovered
                    ToolTip.text: Mgr.reloading
                                  ? qsTr("A reload is already running for this chat")
                                  : qsTr("Replay this conversation from the server, ignoring the local cache")
                    enabled: !Mgr.reloading
                    onClicked: Mgr.reloadSessionFromStart()
                }

                // Per-conversation tool indicator: toggles the tools panel open
                // from the right of the chat area. A plain native Button (no
                // custom background) so the label/icon render with theme colors
                // and it behaves like a standard control.
                // Reload progress. A reload throws the cached transcript away and
                // rebuilds it from the server, which on a long thread is a wait
                // with nothing to look at — so it says how far along it is. A 3px
                // bar and the message count, nothing louder.
                RowLayout {
                    id: reloadProgressRow
                    Layout.fillWidth: true
                    spacing: Theme.spacing.s2
                    visible: Mgr.reloading
                    Controls.ProgressBar {
                        Layout.fillWidth: true
                        implicitHeight: 3
                        from: 0
                        to: Math.max(1, Mgr.replayTotal)
                        value: Mgr.replayLoaded
                        // Nothing to divide by yet (the server's messageCount has
                        // not been probed): show movement rather than a bar that
                        // sits at zero and looks stalled.
                        indeterminate: Mgr.replayTotal <= 0
                    }
                    Controls.Label {
                        textFormat: Text.PlainText
                        renderType: Text.NativeRendering
                        font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.78))
                        color: Kirigami.Theme.disabledTextColor
                        text: Mgr.replayTotal > 0
                              ? qsTr("%1 / %2").arg(Mgr.replayLoaded).arg(Mgr.replayTotal)
                              : qsTr("%1 messages").arg(Mgr.replayLoaded)
                    }
                }

                Controls.Button {
                    id: toolsPill
                    // This chat's OWN wire, not the main socket: a peer-owned chat rides
                    // its roam connection, and `Mgr.online` hid the tools panel there
                    // even though the peer serves it.
                    visible: Mgr.wireUpForCurrentChat && page.gooseSupported
                    text: Mgr.tools.length === 0 ? qsTr("Tools") : qsTr("Tools") + " " + Mgr.tools.length
                    icon.name: "settings-configure"
                    ToolTip.visible: hovered
                    ToolTip.text: qsTr("Configure tools for this chat")
                    onClicked: page.toggleToolsPanel()
                }

                Controls.Button {
                    id: artifactsPill
                    visible: Mgr.wireUpForCurrentChat && page.gooseSupported
                    text: qsTr("Files")
                    icon.name: "folder"
                    ToolTip.visible: hovered
                    ToolTip.text: qsTr("Files and images in this chat")
                    onClicked: artifactsDialog.open()
                }
            }
        }

        // The context strip is GONE from the transcript. It was a whole chrome row above
        // the conversation for one number; the monitor is a donut in the composer strip now
        // (where the model, the effort and the send button already are), and what FILLS the
        // window — plus Compact and Clear — lives in the side panel's Context section.
        // Nothing about it is per-turn, so nothing about it belongs above the transcript.

        // ----- the chat's middle band: everything between the header and the composer ----
        // The panel lives HERE rather than beside the whole page, so the header bar and the
        // composer run the chat's full width — they belong to the conversation, not to one
        // column of it. The divider between transcript and panel is still draggable.
        SplitView {
            id: chatSplit
            Layout.fillWidth: true
            Layout.fillHeight: true
            orientation: Qt.Horizontal
            // Remember the transcript ↔ side-panel width across restarts (grouse#107).
            // Only a user drag writes it, so a window resize cannot clobber the choice.
            onResizingChanged: if (!resizing && sidePanel.visible)
                Mgr.setSidePanelWidth(Math.round(sidePanel.width))

            ColumnLayout {
                id: chatBody
                SplitView.fillWidth: true
                SplitView.fillHeight: true
                spacing: 0

                // Pinned MCP-App dock (top): the app's one live view while pinned. The
                // divider on its bottom edge drags to resize (live), ratio persisted per
                // session.
                Item {
                    id: topDock
                    Layout.fillWidth: true
                    readonly property string appKey: page.pins && page.pins.top !== undefined ? page.pins.top : ""
                    visible: appKey.length > 0
                    property real ratio: 0.35
                    readonly property real persistedRatio: page.pins && page.pins.topRatio !== undefined
                                                            ? page.pins.topRatio : 0.35
                    Component.onCompleted: ratio = persistedRatio
                    onPersistedRatioChanged: if (!topDrag.active) ratio = persistedRatio
                    Layout.preferredHeight: visible ? Math.round(ratio * pageColumn.height) : 0

                    Rectangle { anchors.fill: parent; color: Kirigami.Theme.alternateBackgroundColor }

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.bottomMargin: topHandle.height
                        spacing: 2
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.leftMargin: Kirigami.Units.smallSpacing
                            Layout.rightMargin: Kirigami.Units.smallSpacing
                            Layout.topMargin: Kirigami.Units.smallSpacing
                            Controls.Label {
                                text: qsTr("Pinned · top")
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                color: Kirigami.Theme.disabledTextColor
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                            }
                            Controls.Button { text: qsTr("Unpin"); onClicked: Mgr.unpinApp("top") }
                        }
                        Loader {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            active: topDock.visible
                            source: "AppView.qml"
                            onLoaded: if (item) item.appKey = topDock.appKey
                        }
                    }

                    Rectangle {
                        id: topHandle
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.bottom: parent.bottom
                        height: 12
                        color: "transparent"
                        Rectangle {
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            height: 1
                            color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                 : Kirigami.Theme.disabledTextColor
                        }
                        Rectangle {
                            anchors.centerIn: parent
                            width: 44
                            height: 5
                            radius: height / 2
                            color: topHover.hovered || topDrag.active
                                   ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
                            opacity: topHover.hovered || topDrag.active ? 1 : 0.55
                        }
                        property real lastY: 0
                        HoverHandler { id: topHover; cursorShape: Qt.SizeVerCursor }
                        DragHandler {
                            id: topDrag
                            target: null
                            onActiveChanged: {
                                if (active) topHandle.lastY = centroid.scenePosition.y
                                else Mgr.setPinRatio("top", topDock.ratio)
                            }
                            onCentroidChanged: if (active) {
                                var y = centroid.scenePosition.y
                                topDock.ratio = Math.max(0.15, Math.min(0.85,
                                    topDock.ratio + (y - topHandle.lastY) / pageColumn.height))
                                topHandle.lastY = y
                            }
                        }
                    }
                }

                // The Assistant chat carries the board: what needs him, what is being
                // worked on, what is waiting on others; the full list is one click deeper.
                AssistantBoard {
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.smallSpacing
                    visible: Mgr.onAssistant && page.gooseSupported
                }

                // A thread chat's rows, above its own conversation: what the area holds, so
                // the chat about it is read in context. Collapsed by default — the panel is
                // a reminder of the thread, not the subject of the chat.
                Rectangle {
                    id: threadPanel
                    readonly property string label: Mgr.currentThreadLabel
                    readonly property var items: page.threadRows(Mgr.myDayOpen, threadPanel.label)
                    readonly property var tasks: page.threadRows(Mgr.myDayHanded, threadPanel.label)
                    // OPEN by default: a thread chat exists so the area's cards sit right
                    // there, above the conversation. Collapsed made the panel read as a chip
                    // that had to be discovered before it said anything.
                    property bool expanded: true
                    onLabelChanged: expanded = true
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.smallSpacing
                    Layout.preferredHeight: visible ? panelCol.implicitHeight + Theme.spacing.s2 : 0
                    visible: page.gooseSupported && label.length > 0 && (items.length + tasks.length) > 0
                    radius: Theme.radius.md
                    color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                                   Kirigami.Theme.textColor.b, 0.05)

                    ColumnLayout {
                        id: panelCol
                        anchors.fill: parent
                        anchors.margins: Theme.spacing.s2
                        spacing: Theme.spacing.half

                        // The MouseArea is the row, not an overlay inside it: a layout
                        // positions and sizes its own children, so `anchors.fill: parent` on
                        // a MouseArea placed in the RowLayout is undefined behavior (Qt warns
                        // and the hit area is then the layout's business, not ours).
                        MouseArea {
                            id: threadHeader
                            Layout.fillWidth: true
                            implicitHeight: headerRow.implicitHeight
                            onClicked: threadPanel.expanded = !threadPanel.expanded

                            RowLayout {
                                id: headerRow
                                anchors.fill: parent
                                spacing: Theme.spacing.s2
                                Controls.Label {
                                    text: threadPanel.label.indexOf("issue-") === 0 && threadPanel.items.length > 0
                                          ? String(threadPanel.items[0].title || "")
                                          : Mgr.threadName(threadPanel.label)
                                    textFormat: Text.PlainText
                                    elide: Text.ElideRight
                                    font.weight: Font.DemiBold
                                    Layout.fillWidth: true
                                    renderType: Text.NativeRendering
                                }
                                Controls.Label {
                                    readonly property var parts: {
                                        const p = []
                                        if (threadPanel.items.length > 0)
                                            p.push(qsTr("%1 open").arg(threadPanel.items.length))
                                        if (threadPanel.tasks.length > 0)
                                            p.push(qsTr("%1 handed over").arg(threadPanel.tasks.length))
                                        return p
                                    }
                                    text: parts.join(" · ")
                                    color: Kirigami.Theme.disabledTextColor
                                    font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.8))
                                    renderType: Text.NativeRendering
                                }
                                Kirigami.Icon {
                                    source: threadPanel.expanded ? "arrow-down" : "arrow-right"
                                    implicitWidth: 12
                                    implicitHeight: 12
                                }
                            }
                        }

                        Repeater {
                            model: threadPanel.expanded
                                   ? (threadPanel.tasks.length + threadPanel.items.length) : 0
                            delegate: Controls.Label {
                                // Handed-over work first, then the open loops: one is waiting
                                // for a look, the other is waiting for the world.
                                readonly property var task: index < threadPanel.tasks.length
                                                            ? threadPanel.tasks[index] : null
                                readonly property var item: task === null
                                    ? threadPanel.items[index - threadPanel.tasks.length] : null
                                Layout.fillWidth: true
                                topPadding: Theme.spacing.half
                                textFormat: Text.PlainText
                                wrapMode: Text.Wrap
                                maximumLineCount: 2
                                elide: Text.ElideRight
                                font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                                color: task !== null ? Kirigami.Theme.textColor
                                                     : Kirigami.Theme.disabledTextColor
                                text: task !== null
                                      ? ((task.state === "review" ? qsTr("ready · ") : qsTr("working · "))
                                         + task.title
                                         + ((task.result || "").length > 0 ? " — " + task.result : ""))
                                      : (item.title + ((Mgr.rowMeta(item, false)).length > 0
                                                       ? " — " + Mgr.rowMeta(item, false) : ""))
                            }
                        }
                    }
                }

                Column {
                    visible: Mgr.messageModel.count === 0
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.largeSpacing
                    spacing: Kirigami.Units.smallSpacing

                    BusyIndicator {
                        anchors.horizontalCenter: parent.horizontalCenter
                        visible: page.startingUp()
                        running: page.startingUp()
                    }
                    Controls.Label {
                        text: page.startingUp() ? page.busyLabel()
                              : (Mgr.online && Mgr.messageModel.count === 0
                                 ? qsTr("Start a new conversation") : page.hintText)
                        anchors.horizontalCenter: parent.horizontalCenter
                        horizontalAlignment: Text.AlignHCenter
                        color: Kirigami.Theme.disabledTextColor
                        font.pixelSize: Math.max(12, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.92))
                        renderType: Text.NativeRendering
                    }
                }

                // Chat list, wrapped so the scroll-to-bottom button can overlay it.
                // The bottom margin keeps the last message (and the waiting indicator)
                // from colliding with the input bar.
                Item {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    Layout.bottomMargin: Kirigami.Units.largeSpacing

                    // Every row is a cheap SHELL laid out by a Column, not a
                    // virtualized ListView: ListView rewrites all rows' positions
                    // when a delegate's height changes while scrolled (measured:
                    // shrinking a row above the viewport shifted every row by -2d
                    // while contentHeight stayed the plain sum, so pinToEnd landed
                    // short of the newest row). A Column positions rows from y=0 by
                    // their heights — exact, contentHeight literally its height —
                    // and the heavy bubble inside each shell is Loader-gated to the
                    // viewport, so this does not render all markdown at once.
                    Flickable {
                    id: list
                    objectName: "transcriptView"
                    anchors.fill: parent
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    contentWidth: width
                    contentHeight: listColumn.height
                    // Every way the reader can move — drag, flick, wheel, trackpad,
                    // scrollbar — changes contentY, and every programmatic jump does
                    // too. Both are read from the same position: atEndNow() compares
                    // contentY with contentHeight - height, so a pin landing at the end
                    // keeps the follow on and a scroll away turns it off.
                    onContentYChanged: {
                        if (!page.pendingFirstScroll && !page.pendingRestore
                                && page.userScrolling())
                            page.setFollowEnd(page.atEndNow())
                        // Skip only while a shell height change has the layout
                        // mid-pass (see layoutSettling): any other move — the
                        // reader's or a programmatic jump — keeps the anchor true.
                        if (!page.adjustingScroll && !page.layoutSettling)
                            page.updateTopAnchor()
                        page.maybeLoadOlder()
                    }
                    // Rows measuring, images decoding and text streaming all move the
                    // end: one pin pass each while the reader is following it.
                    onContentHeightChanged: {
                        page.applySessionScroll()
                        if (!page.pendingFirstScroll && !page.pendingRestore
                                && list.contentY > page.maxScrollY() + 0.5)
                            list.contentY = page.maxScrollY()
                        if (page.pinnedToEnd)
                            page.pinToEnd()
                    }
                    onHeightChanged: {
                        page.applySessionScroll()
                        if (page.pinnedToEnd)
                            page.pinToEnd()
                    }
                    // A user gesture (drag, flick, wheel animation, scrollbar drag)
                    // decides follow when it settles; a programmatic/layout move
                    // never does.
                    onMovementEnded: page.settleUserScroll()
                    onFlickEnded: page.settleUserScroll()
                    onDraggingChanged: if (!list.dragging && !list.moving && !list.flicking)
                                           page.settleUserScroll()
                    ScrollBar.vertical: ScrollBar {
                        id: listScrollBar
                        policy: ScrollBar.AsNeeded
                        onPressedChanged: if (!pressed && !list.moving && !list.flicking
                                              && !list.dragging)
                                              page.settleUserScroll()
                    }

                    Column {
                        id: listColumn
                        width: list.width
                        spacing: Kirigami.Units.largeSpacing
                        onChildrenChanged: page.applySessionScroll()

                    // Row shell: a cheap Item whose height is the row's measured (or
                    // remembered) height, plus a Loader that builds the bubble only
                    // while the row is in or near the viewport.
                    Repeater {
                    id: rowRepeater
                    model: Mgr.messageModel
                    delegate: Item {
                        id: shell
                        width: list.width

                        // `model.id` is the core's stable row key (message id,
                        // tool_call_id or @n) — the same key the model indexes by. A row
                        // that leaves the viewport keeps the height it last measured, so
                        // the layout never moves on its own; an unmeasured row uses a
                        // cheap fallback.
                        readonly property string rowKey: model.id ? String(model.id) : ""
                        readonly property bool nearViewport: {
                            if (!page.bodiesEnabled)
                                return false
                            // A fresh shell sits at y=0 until the Column positions it;
                            // treating that as "near" built every bubble at once.
                            if (!(index === 0 || y > 0.5))
                                return false
                            const h = page.rowHeightFor(shell.rowKey)
                            return y + h >= list.contentY - page.rowPreload
                                && y <= list.contentY + list.height + page.rowPreload
                        }
                        property real lastHeight: 0
                        height: rowLoader.item ? rowLoader.item.height
                              : page.rowHeightFor(shell.rowKey)

                        // The body's height changed (loaded, streamed, decoded an
                        // image, collapsed): remember it and keep the viewport steady.
                        onHeightChanged: {
                            const d = height - lastHeight
                            const first = lastHeight <= 0
                            lastHeight = height
                            // A fresh shell's first height (0 → fallback) is not a
                            // shift: its y is not assigned yet, so treating it as a
                            // change above the viewport would nudge contentY.
                            if (first || Math.abs(d) < 0.5)
                                return
                            if (rowLoader.item)
                                page.rememberRowHeight(shell.rowKey, height)
                            page.rowHeightShifted(shell, d)
                        }
                        onRowKeyChanged: lastHeight = height

                        Loader {
                            id: rowLoader
                            width: parent.width
                            active: false
                            sourceComponent: rowBody
                        }
                        // Delayed: activation reads `y`, which the Column derives
                        // from the heights, which derive from the loaded body — bound
                        // synchronously that is a binding loop.
                        Binding {
                            target: rowLoader
                            property: "active"
                            value: shell.nearViewport
                            delayed: true
                        }

                        // Inline Component (not a separate file): the body reads
                        // `model.<role>` from THIS delegate's context, which a Loader's
                        // inline Component inherits. Reads role names from the
                        // MessageListModel via `model.<role>`.
                        Component {
                            id: rowBody
                            Item {
                                id: mdel
                                width: shell.width

                        readonly property string messageRole: model.role ? model.role : ""
                        readonly property string messageText: model.text ? model.text : ""
                        readonly property string messageHtml: model.html ? model.html : ""
                        // Roles are CONTEXT properties on a delegate, not members of the
                        // delegate Item: a role read as `mdel.blocks` is always undefined, whatever the
                        // model holds. That silently killed the fenced-code render — a row
                        // with code is given `blocks` and deliberately no `html`, so the flat
                        // TextEdit's `messageHtml || messageText` fell back to raw markdown
                        // and the code panes got undefined. Wrapped like every other role.
                        readonly property var messageBlocks: model.blocks ? model.blocks : []
                        readonly property string messageTitle: model.title ? model.title : ""
                        readonly property string messageDetail: model.detail ? model.detail : ""
                        readonly property string messageOutput: model.output ? model.output : ""
                        readonly property string messageStatus: model.status ? model.status : ""
                        readonly property var messageImages: model.images ? model.images : []
                        // Non-image attachments: {name, kind, icon, size, subtitle}
                        readonly property var messageFiles: model.files ? model.files : []
                        readonly property string messageUsage: model.usage ? String(model.usage) : ""
                        readonly property string messageChartData: model.chartData ? String(model.chartData) : ""
                        readonly property string messageAppHtml: model.appHtml ? String(model.appHtml) : ""
                        readonly property string messageAppKey: model.appKey ? String(model.appKey) : ""
                        readonly property var messageCalls: model.calls ? model.calls : []
                        // A delegate's child activity (the SUBAGENT's own tool calls): the
                        // server keeps subagent sessions off ACP and forwards these onto the
                        // delegate row, so this IS the child's visible work.
                        readonly property var messageSteps: model.steps ? model.steps : []
                        // A tool run's framing (issue #13): the one-line label and the
                        // thinking the core absorbed into it.
                        readonly property string messageSummary: model.summary ? model.summary : ""
                        readonly property string messageStepThought: model.stepThought ? model.stepThought : ""

                        readonly property bool isUser: mdel.messageRole === "user"
                        readonly property bool isAgent: mdel.messageRole === "agent"
                        readonly property bool isTool: mdel.messageRole === "tool"
                        readonly property bool isToolGroup: mdel.messageRole === "toolgroup"
                        readonly property bool isThought: mdel.messageRole === "thought"
                        readonly property bool isError: mdel.messageRole === "error"
                        // The dev advisor's note: an ordinary row in the stream, badged by
                        // severity (docs/ADVISOR.md).
                        readonly property bool isAdvisor: mdel.messageRole === "advisor"
                        readonly property string advisorSeverity: model.advisorSeverity || ""
                        // A server card on an agent row (docs/CARDS.md): drawn by
                        // CardBubble instead of the reply bubble.
                        readonly property var messageCard: model.card ? model.card : null
                        readonly property bool isCard: mdel.isAgent && mdel.messageCard !== null
                        readonly property bool isChart: mdel.messageRole === "chart"
                        readonly property bool isMcpApp: mdel.messageRole === "mcpapp"
                        // A file the SERVER shared: the row is a reference, and the card
                        // is also the download (see FileCard.qml).
                        readonly property bool isFile: mdel.messageRole === "file"
                        readonly property var fileRef: mdel.messageFiles.length > 0 ? mdel.messageFiles[0] : ({})
                        readonly property var fileMeta: mdel.isFile
                            ? page.fileCardInfo(String(fileRef.path || ""), String(fileRef.name || ""),
                                                String(fileRef.mime || ""), Number(fileRef.size || 0))
                            : ({})
                        readonly property var fileProgress: mdel.isFile
                            ? page.fileState(String(fileRef.path || "")) : ({})
                        // A shared IMAGE is the reply's own content, so it paints inline and
                        // is fetched without a tap (ImageCard). Anything else keeps the
                        // download card.
                        readonly property bool inlineFileImage: mdel.isFile
                            && page.inlineImage(String(fileRef.mime || ""), String(fileRef.name || ""),
                                                Number(fileRef.size || 0))
                        // True when QtWebEngine was compiled in: MCP Apps render inline
                        // (AppView) instead of the browser-handoff chip.
                        readonly property bool inlineApps: Mgr.inlineAppsEnabled()

                        // A native Canvas chart reserves ~220-266px depending on type + title.
                        readonly property real chartH: (function() {
                            if (mdel.messageChartData.length === 0) return 140
                            var spec = null
                            try { spec = JSON.parse(mdel.messageChartData) } catch (e) { return 140 }
                            var base = (spec.type === "pie" || spec.type === "doughnut") ? 240 : 220
                            // goose's flat ChartData carries `title`; a Chart.js config
                            // carries it under options.title.text.
                            if (spec.title || (spec.options && spec.options.title && spec.options.title.text)) base += 26
                            return base
                        })()

                        readonly property real pad: Kirigami.Units.smallSpacing * 2
                        readonly property real gap: Kirigami.Units.largeSpacing * 1.5
                        // QQC2's vertical scrollbar overlays the transcript viewport;
                        // reserve its width so bubbles/chips never sit underneath it.
                        readonly property real scrollbarReserve: Kirigami.Units.gridUnit * 1.5
                        readonly property real maxW: Math.max(0, mdel.width - mdel.gap * 2 - mdel.scrollbarReserve)
                        readonly property real bubbleW: Math.min(mdel.maxW, 620)
                        readonly property real userBubbleW: Math.min(mdel.maxW * 0.72, 500)
                        readonly property real agentBubbleW: Math.min(mdel.maxW, 660)
                        readonly property int truncOutput: 4000   // perf/scroll cap for tool output

                        // Tool chips start collapsed. The open state lives in the
                        // message model (ExpandedRole) — keyed by a stable row uid —
                        // so it survives both scrolling away and the row being
                        // recycled under reuseItems.
                        readonly property bool toolOpen: !!model.expanded
                        // Thoughts start collapsed, even mid-turn; the open state lives
                        // in the message model (ExpandedRole) so it survives scrolling.
                        readonly property bool thoughtOpen: !!model.expanded

                        function shortOutput() {
                            return mdel.messageOutput.length > mdel.truncOutput
                                ? mdel.messageOutput.substring(0, mdel.truncOutput) + "…"
                                : mdel.messageOutput
                        }
                        function statusText() {
                            return mdel.messageStatus === "completed" ? ("✓ " + qsTr("done"))
                                 : mdel.messageStatus === "failed" ? qsTr("failed") : mdel.messageStatus
                        }
                        function groupTitle() {
                            // The run's own label first — the model's framing of what it
                            // was doing. The call-count fallback is only for a run with
                            // nothing to draw on.
                            if (mdel.messageSummary.length > 0) return mdel.messageSummary
                            if (mdel.messageCalls.length === 0) return qsTr("Tool calls")
                            var first = String(mdel.messageCalls[0].title || qsTr("call"))
                            var same = true
                            for (var i = 1; i < mdel.messageCalls.length; i++) {
                                if (String(mdel.messageCalls[i].title || qsTr("call")) !== first) {
                                    same = false
                                    break
                                }
                            }
                            return same ? mdel.messageCalls.length + " × " + first
                                        : mdel.messageCalls.length + " " + qsTr("tool calls")
                        }
                        function callStatus(call) {
                            return call.status === "completed" ? "✓ " + qsTr("done")
                                 : call.status === "failed" ? qsTr("failed") : call.status
                        }
                        function toolChipTitle() {
                            // A lone call framed by the model's thinking reads as that
                            // framing; otherwise the raw tool title is all there is.
                            if (mdel.messageSummary.length > 0) return mdel.messageSummary
                            return qsTr("Tool") + ": " + (mdel.messageTitle || qsTr("call"))
                        }

                        height: mdel.isUser ? userBubble.implicitHeight
                             : mdel.isCard ? cardBubble.implicitHeight
                             : mdel.isAgent ? agentBubble.implicitHeight
                             : mdel.isTool ? (toolLoader.item ? toolLoader.item.implicitHeight : 0)
                             : mdel.isToolGroup ? (toolGroupLoader.item ? toolGroupLoader.item.implicitHeight : 0)
                             : mdel.isThought ? thoughtBlock.implicitHeight
                             : mdel.isChart ? mdel.chartH + mdel.pad * 2
                             : mdel.isMcpApp ? mcpAppChip.implicitHeight
                             : mdel.isFile ? (mdel.inlineFileImage ? imageCard.implicitHeight
                                                                   : fileCard.implicitHeight)
                             : mdel.isAdvisor ? advisorRow.implicitHeight
                             : errorBanner.implicitHeight

                        // The selectable bubble text under the cursor (user or agent).
                        // When the message rendered as blocks (fenced code), the target
                        // is the blocks column's one editable — with several chunks the
                        // selection lives in whichever has focus, not a single bubble.
                        readonly property bool hasBlocks:
                            (mdel.isUser || mdel.isAgent) && mdel.messageBlocks.length > 0

                        // The selectable bubble text under the cursor (user or agent).
                        // When the message rendered as blocks (fenced code), the
                        // editable lives in the blocks column (its first prose chunk;
                        // the code panes select independently). The menu's
                        // select-all/copy targets switch away from the flat bubble.
                        readonly property var msgEdit: mdel.hasBlocks
                            ? (mdel.isUser ? userBlocks.editable : agentBlocks.editable)
                            : (mdel.isUser ? userText : agentText)

                        // Right-click menu for the bubble text. Copy takes the selection when
                        // there is one, else the whole message.
                        Controls.Menu {
                            // Comfortable outer margins: the stock popup padding sat the
                            // first and last items almost flush with the border.
                            leftPadding: Kirigami.Units.smallSpacing * 2
                            rightPadding: Kirigami.Units.smallSpacing * 2
                            topPadding: Kirigami.Units.smallSpacing
                            bottomPadding: Kirigami.Units.smallSpacing
                            id: msgMenu
                            Controls.MenuItem {
                                text: qsTr("Copy")
                                enabled: mdel.messageText.length > 0
                                onTriggered: {
                                    const e = mdel.msgEdit
                                    if (e.selectedText.length > 0) {
                                        e.copy()
                                    } else {
                                        e.selectAll()
                                        e.copy()
                                        e.deselect()
                                    }
                                }
                            }
                            Controls.MenuItem {
                                text: qsTr("Select all")
                                enabled: mdel.messageText.length > 0
                                onTriggered: mdel.msgEdit.selectAll()
                            }
                            Controls.MenuSeparator { visible: mdel.isAgent }
                            Controls.MenuItem {
                                text: qsTr("Show stats")
                                visible: mdel.isAgent
                                enabled: mdel.messageUsage.length > 0
                                onTriggered: statsPopup.open()
                            }
                        }

                        // ---------------- user bubble (right) ----------------
                        Rectangle {
                            id: userBubble
                            visible: mdel.isUser
                            anchors.top: parent.top
                            anchors.right: parent.right
                            anchors.rightMargin: mdel.gap + mdel.scrollbarReserve
                            width: mdel.userBubbleW
                            implicitHeight: userCol.implicitHeight + mdel.pad * 2
                            radius: Theme.radius.twoXl
                            color: Kirigami.Theme.highlightColor
                            clip: true

                            Column {
                                id: userCol
                                anchors.fill: parent
                                anchors.margins: mdel.pad
                                spacing: 2
                                Controls.Label {
                                    text: qsTr("You")
                                    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                    renderType: Text.NativeRendering
                                    color: Kirigami.Theme.highlightedTextColor
                                    opacity: 0.86
                                }
                                Column {
                                    id: userImages
                                    visible: mdel.messageImages.length > 0
                                    // Explicit width: a Column inside a Column inherits its
                                    // implicit width, and a delegate that sizes itself from
                                    // `parent.width` then closes a cycle at ZERO — the
                                    // thumbnails had a 140px height and a 0px slot.
                                    width: parent.width
                                    spacing: Kirigami.Units.smallSpacing
                                    Repeater {
                                        model: mdel.messageImages
                                        delegate: Item {
                                            width: userImages.width
                                            height: modelData.image ? 140 : fileChip.implicitHeight
                                            Image {
                                                id: imgThumb
                                                visible: modelData.image
                                                anchors.left: parent.left
                                                source: modelData.url
                                                width: Math.min(parent.width, Math.min(180, implicitWidth))
                                                height: 140
                                                fillMode: Image.PreserveAspectFit
                                                asynchronous: true
                                            }
                                            MouseArea {
                                                anchors.fill: imgThumb
                                                cursorShape: Qt.PointingHandCursor
                                                onClicked: {
                                                    imageViewer.image = modelData.url
                                                    imageViewer.open()
                                                }
                                            }
                                            Rectangle {
                                                id: fileChip
                                                visible: !modelData.image
                                                anchors.left: parent.left
                                                height: 26
                                                width: fileChipRow.implicitWidth + Kirigami.Units.smallSpacing * 2
                                                radius: Theme.radius.xs
                                                color: Qt.lighter(Kirigami.Theme.highlightColor, 1.7)
                                                Row {
                                                    id: fileChipRow
                                                    anchors.centerIn: parent
                                                    spacing: Kirigami.Units.smallSpacing
                                                    Kirigami.Icon {
                                                        source: "text-x-generic"
                                                        implicitWidth: 16
                                                        implicitHeight: 16
                                                    }
                                                    Controls.Label {
                                                        // An image entry is {image, url} and has no name.
                                                        // The chip is hidden for it, but its bindings are
                                                        // still evaluated: undefined cannot reach a QString.
                                                        text: modelData.name !== undefined ? modelData.name : ""
                                                        elide: Text.ElideRight
                                                        color: Kirigami.Theme.highlightedTextColor
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                // The files that rode this prompt, as cards: icon, name,
                                // kind and size. Drawn from the core's own record, so a
                                // replayed row still shows them — this bubble used to
                                // show NOTHING for a non-image attachment, because the
                                // send-time chip queue was only ever populated for
                                // prompts that also carried blocks.
                                Column {
                                    id: userFiles
                                    visible: mdel.isUser && mdel.messageFiles.length > 0
                                    width: parent.width
                                    spacing: Kirigami.Units.smallSpacing
                                    Repeater {
                                        model: mdel.messageFiles
                                        AttachmentCard {
                                            width: userFiles.width
                                            name: modelData.name
                                            icon: modelData.icon
                                            subtitle: modelData.subtitle
                                            fillColor: Qt.rgba(1, 1, 1, 0.14)
                                            foreground: Kirigami.Theme.highlightedTextColor
                                        }
                                    }
                                }
                                // A TextEdit (not a Label) so the text is selectable; right-click
                                // opens the copy menu. A message with fenced code renders as a
                                // BlocksColumn instead — the two are siblings so the bubble
                                // Column lays out whichever is visible.
                                TextEdit {
                                    id: userText
                                    text: mdel.messageHtml || mdel.messageText
                                    visible: !mdel.hasBlocks
                                    // PlainText until the row is finalized: with RichText, Qt
                                    // re-parses + reshapes the WHOLE accumulated message on every
                                    // streamed chunk (quadratic). html is empty while a turn
                                    // streams and is set once at finalize.
                                    textFormat: mdel.messageHtml.length > 0 ? Text.RichText : Text.PlainText
                                    width: mdel.userBubbleW - mdel.pad * 2
                                    wrapMode: TextEdit.Wrap
                                    readOnly: true
                                    selectByMouse: true
                                    persistentSelection: true
                                    cursorVisible: false
                                    color: Kirigami.Theme.highlightedTextColor
                                    selectionColor: Kirigami.Theme.highlightColor
                                    selectedTextColor: Kirigami.Theme.highlightedTextColor
                                    renderType: Text.NativeRendering
                                    onLinkActivated: page.openLink(link)
                                    TapHandler {
                                        acceptedButtons: Qt.RightButton
                                        onTapped: msgMenu.popup()
                                    }
                                }
                                // The split render of a message that carries fenced code:
                                // prose chunks + CodeFence panes, laid out by the same bubble
                                // Column as the flat TextEdit above.
                                BlocksColumn {
                                    id: userBlocks
                                    visible: mdel.hasBlocks
                                    width: mdel.userBubbleW - mdel.pad * 2
                                    blocks: mdel.messageBlocks
                                    userStyle: true
                                }
                            }
                        }

                        // ---------------- agent bubble (left) ----------------

                        // ---------------- agent bubble (left) ----------------
                        Rectangle {
                            id: agentBubble
                            visible: mdel.isAgent && !mdel.isCard
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: mdel.agentBubbleW
                            implicitHeight: agentCol.implicitHeight + mdel.pad * 2
                            radius: Theme.radius.twoXl
                            color: Kirigami.Theme.alternateBackgroundColor
                            border.color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                        : Kirigami.Theme.disabledTextColor
                            border.width: 1
                            clip: true

                            Column {
                                id: agentCol
                                anchors.fill: parent
                                anchors.margins: mdel.pad
                                spacing: 2
                                Controls.Label {
                                    text: qsTr("Goose")
                                    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                    font.weight: Font.DemiBold
                                    renderType: Text.NativeRendering
                                    color: Kirigami.Theme.disabledTextColor
                                }
                                // Selectable; a plain left-click (a tap, not a drag — a drag
                                // selects text) reveals this reply's stats, and right-click opens
                                // the copy menu.
                                TextEdit {
                                    id: agentText
                                    text: mdel.messageHtml || mdel.messageText
                                    visible: !mdel.hasBlocks
                                    // PlainText while streaming (see the user bubble note above);
                                    // RichText once finalize has rendered the markdown to html.
                                    textFormat: mdel.messageHtml.length > 0 ? Text.RichText : Text.PlainText
                                    width: mdel.agentBubbleW - mdel.pad * 2
                                    wrapMode: TextEdit.Wrap
                                    readOnly: true
                                    selectByMouse: true
                                    persistentSelection: true
                                    cursorVisible: false
                                    color: Kirigami.Theme.textColor
                                    selectionColor: Kirigami.Theme.highlightColor
                                    selectedTextColor: Kirigami.Theme.highlightedTextColor
                                    renderType: Text.NativeRendering
                                    onLinkActivated: page.openLink(link)
                                    TapHandler {
                                        acceptedButtons: Qt.LeftButton
                                        onTapped: {
                                            statsPopup.x = point.position.x + 8
                                            statsPopup.y = point.position.y + 8
                                            statsPopup.open()
                                        }
                                    }
                                    TapHandler {
                                        acceptedButtons: Qt.RightButton
                                        onTapped: msgMenu.popup()
                                    }
                                    // Stats used to sit permanently under the reply. They are
                                    // diagnostics — interesting when asking "why was that slow",
                                    // noise the rest of the time — so they surface on demand
                                    // instead of shifting the conversation as they appear.
                                    Controls.Popup {
                                        id: statsPopup
                                        padding: Kirigami.Units.smallSpacing
                                        closePolicy: Controls.Popup.CloseOnEscape | Controls.Popup.CloseOnPressOutside
                                        Controls.Label {
                                            text: mdel.messageUsage.length > 0
                                                  ? mdel.messageUsage
                                                  : qsTr("No stats recorded for this message")
                                            color: Kirigami.Theme.textColor
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
                                            renderType: Text.NativeRendering
                                        }
                                    }
                                }
                                // The split render, agent side. Tapping the proseChunk opens
                                // the stats popup exactly as the flat bubble does, so a message
                                // with code behaves the same as one without.
                                BlocksColumn {
                                    id: agentBlocks
                                    visible: mdel.hasBlocks
                                    width: mdel.agentBubbleW - mdel.pad * 2
                                    blocks: mdel.messageBlocks
                                    TapHandler {
                                        acceptedButtons: Qt.LeftButton
                                        onTapped: (tap) => {
                                            statsPopup.x = tap.position.x + 8
                                            statsPopup.y = tap.position.y + 8
                                            statsPopup.open()
                                        }
                                    }
                                    TapHandler {
                                        acceptedButtons: Qt.RightButton
                                        onTapped: msgMenu.popup()
                                    }
                                }
                            }
                        }
                        // ---------------- tool chip ----------------
                        Loader {
                            id: toolLoader
                            active: mdel.isTool
                            visible: active
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: Math.min(mdel.agentBubbleW * 0.78, 560)
                            height: item ? item.implicitHeight : 0
                            sourceComponent: Component {
                            Rectangle {
                                implicitHeight: chipCol.implicitHeight + mdel.pad * 2
                                radius: Theme.radius.lg
                                color: Qt.lighter(Kirigami.Theme.backgroundColor, 1.18)
                                border.color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                            : Kirigami.Theme.disabledTextColor
                                border.width: 1
    
                                Column {
                                    id: chipCol
                                    anchors.fill: parent
                                    anchors.margins: mdel.pad
                                    spacing: 0
                                    RowLayout {
                                        height: Kirigami.Units.gridUnit * 1.25
                                        width: parent.width
                                        spacing: Kirigami.Units.smallSpacing
                                        Kirigami.Icon {
                                            source: "configure"
                                            implicitWidth: 16
                                            implicitHeight: 16
                                            Layout.alignment: Qt.AlignVCenter
                                        }
                                        Controls.Label {
                                            text: mdel.toolChipTitle()
                                            textFormat: Text.PlainText
                                            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.88))
                                            renderType: Text.NativeRendering
                                            color: Kirigami.Theme.disabledTextColor
                                            elide: Text.ElideRight
                                            verticalAlignment: Text.AlignVCenter
                                            Layout.fillWidth: true
                                        }
                                        Controls.Label {
                                            visible: mdel.messageSteps.length > 0
                                            text: mdel.messageSteps.length + " " + qsTr("steps")
                                            textFormat: Text.PlainText
                                            color: Kirigami.Theme.disabledTextColor
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                            renderType: Text.NativeRendering
                                            verticalAlignment: Text.AlignVCenter
                                        }
                                        Controls.Label {
                                            id: toolStatusLabel
                                            text: mdel.statusText()
                                            textFormat: Text.PlainText
                                            color: mdel.messageStatus === "failed" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                            renderType: Text.NativeRendering
                                            verticalAlignment: Text.AlignVCenter
                                        }
                                    }
                                    // The thinking the core folded into this chip: it is the
                                    // chip's label, so opening the chip shows what the model
                                    // was actually reasoning.
                                    //
                                    // Every label showing model/tool text below is PlainText: QQC2's
                                    // AutoText default parses markup-looking content as rich text, so
                                    // prompt-injected tool output echoed into a thought could render
                                    // <img src=…> and fire an outbound request. Nothing here is meant to
                                    // be rich (the transcript bubbles set their textFormat explicitly too).
                                    Controls.Label {
                                        visible: mdel.toolOpen && mdel.messageStepThought.length > 0
                                        text: mdel.messageStepThought
                                        textFormat: Text.PlainText
                                        width: parent.width
                                        wrapMode: Text.Wrap
                                        opacity: 0.8
                                        bottomPadding: mdel.pad
                                    }
                                    // What the SUBAGENT did under this call (a delegate): goose
                                    // keeps the child session off ACP and forwards its tool calls
                                    // here, so this list is the delegate's visible work.
                                    Column {
                                        visible: mdel.toolOpen && mdel.messageSteps.length > 0
                                        width: parent.width
                                        bottomPadding: mdel.pad
                                        Controls.Label {
                                            text: qsTr("subagent")
                                            textFormat: Text.PlainText
                                            color: Kirigami.Theme.highlightColor
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                        }
                                        Repeater {
                                            // Collapsed chips build no sub-rows: the model
                                            // itself is empty until the chip is opened.
                                            model: mdel.toolOpen ? mdel.messageSteps : []
                                            delegate: Row {
                                                width: parent.width
                                                spacing: Kirigami.Units.smallSpacing
                                                Controls.Label {
                                                    text: "· " + String(modelData.name || "").replace(/_/g, " ")
                                                    textFormat: Text.PlainText
                                                    font.weight: Font.DemiBold
                                                }
                                                Controls.Label {
                                                    text: modelData.detail || ""
                                                    textFormat: Text.PlainText
                                                    elide: Text.ElideRight
                                                    width: Math.max(0, parent.width - parent.children[0].implicitWidth
                                                                    - parent.spacing)
                                                    font.family: "monospace"
                                                    color: Kirigami.Theme.disabledTextColor
                                                }
                                            }
                                        }
                                    }
                                    Controls.Label {
                                        visible: mdel.toolOpen && mdel.messageOutput.length > 0
                                        text: (mdel.messageDetail.length > 0 ? mdel.messageDetail + "\n\n" : "") + mdel.shortOutput()
                                        textFormat: Text.PlainText
                                        width: parent.width
                                        wrapMode: Text.Wrap
                                        opacity: 0.8
                                        font.family: "monospace"
                                    }
    
    Row {
        visible: mdel.toolOpen
        spacing: Kirigami.Units.smallSpacing
        Controls.Button {
            flat: true
            text: qsTr("Hide raw details")
            height: Kirigami.Units.gridUnit * 1.25
            onClicked: Mgr.messageModel.toggleExpanded(index)
        }
        // The output stays a Label (a wrapped TextEdit inside this Column cannot
        // report its height), so copying is explicit — and a command's output or a
        // stack trace is exactly the text a user wants to paste elsewhere.
        Controls.Button {
            flat: true
            text: qsTr("Copy output")
            height: Kirigami.Units.gridUnit * 1.25
            onClicked: Mgr.copyToClipboard(
                (mdel.messageDetail.length > 0 ? mdel.messageDetail + "\n\n" : "")
                + mdel.messageOutput)
        }
    }
                                }
                                TapHandler { onTapped: Mgr.messageModel.toggleExpanded(index) }
                            }
                            }
                        }

                        // Consecutive tool calls share one compact activity chip. Expanding
                        // it reveals each call's input/output while preserving individual
                        // statuses and streaming output.
                        Loader {
                            id: toolGroupLoader
                            active: mdel.isToolGroup
                            visible: active
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: Math.min(mdel.agentBubbleW * 0.78, 560)
                            height: item ? item.implicitHeight : 0
                            sourceComponent: Component {
                            Rectangle {
                                implicitHeight: groupCol.implicitHeight + mdel.pad * 2
                                radius: Theme.radius.lg
                                color: Qt.lighter(Kirigami.Theme.backgroundColor, 1.18)
                                border.color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                            : Kirigami.Theme.disabledTextColor
                                border.width: 1
    
                                Column {
                                    id: groupCol
                                    anchors.fill: parent
                                    anchors.margins: mdel.pad
                                    spacing: Kirigami.Units.smallSpacing
    
                                    RowLayout {
                                        width: parent.width
                                        height: Kirigami.Units.gridUnit * 1.25
                                        spacing: Kirigami.Units.smallSpacing
                                        // Same wrench as the single-call tool chip: the
                                        // grouped chip must read as a tool activity too.
                                        Kirigami.Icon {
                                            source: "configure"
                                            implicitWidth: 16
                                            implicitHeight: 16
                                            Layout.alignment: Qt.AlignVCenter
                                        }
                                        Controls.Label {
                                            text: mdel.groupTitle()
                                            textFormat: Text.PlainText
                                            Layout.fillWidth: true
                                            elide: Text.ElideRight
                                            color: Kirigami.Theme.textColor
                                            font.weight: Font.DemiBold
                                            verticalAlignment: Text.AlignVCenter
                                        }
                                        Controls.Label {
                                            id: groupStatus
                                            text: mdel.toolOpen ? qsTr("hide") : qsTr("show")
                                            color: Kirigami.Theme.disabledTextColor
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                                            verticalAlignment: Text.AlignVCenter
                                        }
                                    }
    
                                    Column {
                                        visible: mdel.toolOpen
                                        width: parent.width
                                        spacing: Kirigami.Units.smallSpacing
                                        // The loop, in order: each call is preceded by the
                                        // thinking the core absorbed for IT, so a long run
                                        // reads as think → act → think → act rather than as a
                                        // wall of "Thinking" blocks beside a wall of chips.
                                        Repeater {
                                            // As the tool chip: a collapsed group builds no
                                            // call rows (they are what expanding reveals).
                                            model: mdel.toolOpen ? mdel.messageCalls : []
                                            delegate: Column {
                                                width: parent.width
                                                spacing: 2
                                                Controls.Label {
                                                    visible: !!modelData.thought
                                                    text: modelData.thought || ""
                                                    textFormat: Text.PlainText
                                                    width: parent.width
                                                    wrapMode: Text.Wrap
                                                    opacity: 0.8
                                                }
                                                Row {
                                                    width: parent.width
                                                    Controls.Label {
                                                        text: modelData.title || qsTr("Tool call")
                                                        textFormat: Text.PlainText
                                                        width: parent.width - callStatusLabel.implicitWidth - parent.spacing
                                                        elide: Text.ElideRight
                                                        font.weight: Font.DemiBold
                                                    }
                                                    Controls.Label {
                                                        id: callStatusLabel
                                                        text: mdel.callStatus(modelData)
                                                        textFormat: Text.PlainText
                                                        color: modelData.status === "failed" ? Kirigami.Theme.negativeTextColor
                                                                                              : Kirigami.Theme.disabledTextColor
                                                    }
                                                }
                                                Controls.Label {
                                                    visible: !!modelData.detail || !!modelData.output
                                                    text: (modelData.detail || "")
                                                          + (modelData.output ? "\n" + modelData.output : "")
                                                    textFormat: Text.PlainText
                                                    width: parent.width
                                                    wrapMode: Text.Wrap
                                                    font.family: "monospace"
                                                    color: Kirigami.Theme.disabledTextColor
                                                }
                                                // A delegate inside the run carries its child's
                                                // work (goose forwards subagent tool calls onto
                                                // the parent row; child sessions are not on ACP).
                                                Repeater {
                                                    model: mdel.toolOpen && modelData.steps ? modelData.steps : []
                                                    delegate: Row {
                                                        width: parent.width
                                                        spacing: Kirigami.Units.smallSpacing
                                                        Controls.Label {
                                                            text: "· " + String(modelData.name || "").replace(/_/g, " ")
                                                            textFormat: Text.PlainText
                                                            opacity: 0.75
                                                        }
                                                        Controls.Label {
                                                            text: modelData.detail || ""
                                                            textFormat: Text.PlainText
                                                            elide: Text.ElideRight
                                                            width: Math.max(0, parent.width
                                                                            - parent.children[0].implicitWidth
                                                                            - parent.spacing)
                                                            font.family: "monospace"
                                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
                                                            color: Kirigami.Theme.disabledTextColor
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                TapHandler { onTapped: Mgr.messageModel.toggleExpanded(index) }
                            }
                            }
                        }

                        // ---------------- chart bubble ----------------
                        Loader {
                            id: chartLoader
                            active: mdel.isChart
                            visible: active
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: mdel.bubbleW
                            height: mdel.chartH + mdel.pad * 2
                            sourceComponent: Component {
                            Rectangle {
                                radius: Theme.radius.xl
                                color: Kirigami.Theme.alternateBackgroundColor
                                border.color: Kirigami.Theme.disabledTextColor
                                border.width: 1
                                clip: true
    
                                ChartBubble {
                                    anchors.fill: parent
                                    anchors.margins: mdel.pad
                                    chartSpec: mdel.messageChartData
                                    title: mdel.messageTitle
                                }
                            }
                            }
                        }

                        // ---------------- MCP-App bubble ----------------
                        // With QtWebEngine (flatpak base app / native package) the app renders
                        // inline in a WebEngineView on the loopback bridge URL. Without it the
                        // same URL opens in the system browser instead, and
                        // this stays a chip. height: the view cannot size itself from content
                        // (size-changed relay is a follow-up), so a generous fixed frame with
                        // in-page scroll.
                        Rectangle {
                            id: mcpAppChip
                            visible: mdel.isMcpApp
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            // Use the whole chat column (capped on an ultrawide window) so a
                            // dashboard isn't squeezed into a phone-width strip.
                            width: Math.min(mdel.maxW, 900)
                            // Inline when WebEngine is compiled in AND the template has
                            // arrived; else the status chip (browser handoff on tap). A
                            // pinned app is not drawn here at all — its live view is the
                            // docked pane, so the row collapses to a slim bar.
                            // Reactive on page.pins: a bare Mgr.appPinned() call has no
                            // signal dependency, so the chip never re-evaluated after an
                            // unpin and stayed stuck on "Unpin".
                            readonly property string pinnedSlot: page.pins
                                ? (page.pins.top === mdel.messageAppKey ? "top"
                                   : (page.pins.bottom === mdel.messageAppKey ? "bottom" : ""))
                                : ""
                            readonly property bool pinned: pinnedSlot.length > 0
                            property bool inlineShow: !pinned && mdel.inlineApps && mdel.messageAppHtml.length > 0
                            // Fill the chat viewport: the app uses the window, scrolling in
                            // place when its content is taller.
                            readonly property real maxViewH: Math.max(240, list.height - 32)
                            property real viewH: maxViewH
                            implicitHeight: pinned ? pinnedBar.implicitHeight + mdel.pad * 2
                                          : inlineShow ? viewH + mdel.pad * 2
                                                       : mcpCol.implicitHeight + mdel.pad * 2
                            radius: Theme.radius.sm
                            color: Qt.lighter(Kirigami.Theme.backgroundColor, 1.18)
                            border.color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                        : Kirigami.Theme.disabledTextColor
                            border.width: 1
                            clip: true

                            // Pinned stand-in: one line, not a second live view.
                            RowLayout {
                                id: pinnedBar
                                visible: mcpAppChip.pinned
                                anchors.fill: parent
                                anchors.margins: mdel.pad
                                Controls.Label {
                                    text: qsTr("Pinned") + " · " + mdel.pinnedSlot
                                          + ": " + (mdel.messageTitle || qsTr("MCP app"))
                                    textFormat: Text.PlainText
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    color: Kirigami.Theme.disabledTextColor
                                }
                                Controls.Button {
                                    text: qsTr("Unpin")
                                    onClicked: Mgr.unpinApp(mdel.pinnedSlot)
                                }
                            }

                            Column {
                                id: mcpCol
                                visible: !mcpAppChip.inlineShow && !mcpAppChip.pinned
                                anchors.fill: parent
                                anchors.margins: mdel.pad
                                spacing: 0
                                Row {
                                    height: Kirigami.Units.gridUnit * 1.25
                                    width: parent.width
                                    Controls.Label {
                                        text: qsTr("Visualization") + ": " + (mdel.messageTitle || qsTr("call"))
                                        textFormat: Text.PlainText
                                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                        color: Kirigami.Theme.disabledTextColor
                                        elide: Text.ElideRight
                                        width: parent.width - mcpStatus.implicitWidth - parent.spacing
                                        verticalAlignment: Text.AlignVCenter
                                    }
                                    Controls.Label {
                                        id: mcpStatus
                                        text: mdel.messageStatus === "failed" ? qsTr("failed")
                                             : mdel.messageAppHtml.length > 0 ? qsTr("template ready")
                                             : mdel.messageStatus
                                        color: mdel.messageStatus === "failed" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                                        verticalAlignment: Text.AlignVCenter
                                    }
                                }
                                Controls.Label {
                                    visible: mdel.toolOpen
                                    text: mdel.messageDetail
                                    textFormat: Text.PlainText
                                    width: parent.width
                                    wrapMode: Text.Wrap
                                    opacity: 0.8
                                    font.family: "monospace"
                                }
                                RowLayout {
                                    visible: mdel.messageAppHtml.length > 0 && mdel.toolOpen
                                    width: parent.width
                                    spacing: Kirigami.Units.smallSpacing
                                    Controls.Label {
                                        // org.kde.Platform ships no QtWebEngine, so the app renders
                                        // in the user's browser — but interactively: grouse serves the
                                        // page over loopback with a host shim (AppBridgeServer), so
                                        // ui/initialize resolves and ui/message posts back into this chat.
                                        text: qsTr("Opens in your browser with a live bridge back to this chat.")
                                        Layout.fillWidth: true
                                        wrapMode: Text.Wrap
                                        opacity: 0.6
                                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.8
                                    }
                                    Controls.Button {
                                        text: qsTr("Open App")
                                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                                        onClicked: Mgr.openAppInHtml(mdel.messageAppKey)
                                    }
                                }
                            }

                            Loader {
                                id: mcpAppView
                                anchors.fill: parent
                                anchors.margins: mdel.pad
                                // Loaded by source STRING, not a Component: when WebEngine
                                // is compiled out (mgrInlineApps false) the loader is never
                                // active, so AppView.qml — and its QtWebEngine import — is
                                // never fetched. That would fail to load in the base
                                // runtime without the base app.
                                active: mcpAppChip.inlineShow
                                source: "AppView.qml"
                                onLoaded: if (item) item.appKey = mdel.messageAppKey
                            }

                            // Floating pin control. Composited over the WebEngine texture,
                            // so it stays clickable; pinning moves the live view to the dock.
                            Controls.ToolButton {
                                visible: mcpAppChip.inlineShow
                                anchors.top: parent.top
                                anchors.right: parent.right
                                anchors.margins: 4
                                icon.name: "window-pin"
                                onClicked: pinMenu.open()
                                ToolTip.visible: hovered
                                ToolTip.text: qsTr("Pin this app to the top or bottom")
                                Menu {
                                    // Comfortable outer margins: the stock popup padding sat the
                                    // first and last items almost flush with the border.
                                    leftPadding: Kirigami.Units.smallSpacing * 2
                                    rightPadding: Kirigami.Units.smallSpacing * 2
                                    topPadding: Kirigami.Units.smallSpacing
                                    bottomPadding: Kirigami.Units.smallSpacing
                                    id: pinMenu
                                    MenuItem {
                                        text: qsTr("Pin to top")
                                        onTriggered: Mgr.pinApp(mdel.messageAppKey, "top")
                                    }
                                    MenuItem {
                                        text: qsTr("Pin to bottom")
                                        onTriggered: Mgr.pinApp(mdel.messageAppKey, "bottom")
                                    }
                                }
                            }

                            TapHandler {
                                enabled: !mcpAppChip.inlineShow && !mcpAppChip.pinned
                                onTapped: Mgr.messageModel.toggleExpanded(index)
                            }
                        }

                        // ---------------- collapsible thinking ----------------
                        Item {
                            id: thoughtBlock
                            visible: mdel.isThought
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            anchors.right: parent.right
                            anchors.rightMargin: mdel.gap + mdel.scrollbarReserve
                            implicitHeight: thoughtCol.implicitHeight

                            Column {
                                id: thoughtCol
                                width: parent.width
                                spacing: 0
                                Controls.Button {
                                    flat: true
                                    text: mdel.thoughtOpen ? qsTr("Thinking") + " -" : qsTr("Thinking") + " >"
                                    height: Kirigami.Units.gridUnit * 1.25
                                    onClicked: Mgr.messageModel.toggleExpanded(index)
                                    opacity: 0.7
                                }
                                Controls.Label {
                                    visible: mdel.thoughtOpen
                                    text: mdel.messageText
                                    textFormat: Text.PlainText
                                    width: parent.width
                                    wrapMode: Text.Wrap
                                    opacity: 0.7
                                    font.italic: true
                                }
                            }
                        }

                        // ---------------- shared file card ----------------
                        // A file the SERVER shared: name, type and size came down with
                        // the tool call; the bytes did not (a blob in a tool result is
                        // stored in the session, replayed on every open and shown to the
                        // model). The card is the download.
                        FileCard {
                            id: fileCard
                            visible: mdel.isFile && !mdel.inlineFileImage
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: Math.min(mdel.maxW, 440)
                            fileName: String(mdel.fileMeta.name || mdel.messageText)
                            icon: String(mdel.fileMeta.icon || "application-octet-stream")
                            subtitle: String(mdel.fileMeta.subtitle || "")
                            phase: String(mdel.fileProgress.state || "idle")
                            received: Number(mdel.fileProgress.received || 0)
                            total: Number(mdel.fileProgress.total || 0)
                            failure: String(mdel.fileProgress.failure || "")
                            onDownloadRequested: page.downloadFile(
                                mdel, String(mdel.fileRef.path || ""), String(mdel.fileRef.name || ""),
                                String(mdel.fileRef.mime || ""), String(mdel.fileRef.sha256 || ""))
                            onOpenRequested: {
                                const local = String(mdel.fileProgress.localPath || "")
                                if (local.length > 0)
                                    Mgr.openLocalFile(local)
                            }
                        }

                        // ---------------- shared image, inline ----------------
                        // The same reference, painted as the picture: an image a reply shares is
                        // part of the reply, so it arrives without a tap and reads at a glance.
                        ImageCard {
                            id: imageCard
                            objectName: "imageCard"
                            visible: mdel.isFile && mdel.inlineFileImage
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: Math.min(mdel.maxW, 440)
                            fileName: String(mdel.fileRef.name || mdel.messageText)
                            subtitle: String(mdel.fileMeta.subtitle || "")
                            imagePath: String(mdel.fileProgress.localPath || "")
                            phase: String(mdel.fileProgress.state || "idle")
                            received: Number(mdel.fileProgress.received || 0)
                            total: Number(mdel.fileProgress.total || 0)
                            failure: String(mdel.fileProgress.failure || "")
                            // Fetch as the row appears. A delegate is created when the row comes
                            // into view, which is exactly when the bytes are wanted; the guard
                            // keeps a re-created delegate from starting a second fetch (the map
                            // already holds `downloading`/`saved` from the first).
                            Component.onCompleted: {
                                if (!visible || String(mdel.fileProgress.state || "") !== "")
                                    return
                                page.downloadFile(
                                    mdel, String(mdel.fileRef.path || ""), String(mdel.fileRef.name || ""),
                                    String(mdel.fileRef.mime || ""), String(mdel.fileRef.sha256 || ""))
                            }
                            onDownloadRequested: page.downloadFile(
                                mdel, String(mdel.fileRef.path || ""), String(mdel.fileRef.name || ""),
                                String(mdel.fileRef.mime || ""), String(mdel.fileRef.sha256 || ""))
                            // No `onOpenRequested` handler on purpose: the card opens its own
                            // enlarged view, so wiring the system viewer here too would open the
                            // picture twice, in two different applications.
                        }

                        CardBubble {
                            id: cardBubble
                            visible: mdel.isCard
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            width: mdel.agentBubbleW
                            card: mdel.messageCard || ({})
                            fallbackText: mdel.messageText
                            board: Mgr.myDayOpen
                            boardReady: Mgr.tasksLoaded
                        }

                        // ---------------- dev advisor note ----------------
                        // The advisor's note, drawn like any other stream row and marked by a
                        // severity gutter, the icon and the word "Advisor" — no card, no panel
                        // (docs/ADVISOR.md).
                        Item {
                            id: advisorRow
                            visible: mdel.isAdvisor
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            anchors.right: parent.right
                            anchors.rightMargin: mdel.gap + mdel.scrollbarReserve
                            implicitHeight: advRow.implicitHeight + Kirigami.Units.smallSpacing * 2
                            readonly property color severityColor: mdel.advisorSeverity === "blocker"
                                                                  ? Kirigami.Theme.negativeTextColor
                                                                  : mdel.advisorSeverity === "nit"
                                                                    ? Kirigami.Theme.disabledTextColor
                                                                    : Kirigami.Theme.highlightColor

                            Rectangle {
                                id: advGutter
                                anchors.left: parent.left
                                anchors.top: parent.top
                                anchors.bottom: parent.bottom
                                anchors.topMargin: Kirigami.Units.smallSpacing
                                anchors.bottomMargin: Kirigami.Units.smallSpacing
                                width: 3
                                radius: 2
                                color: advisorRow.severityColor
                            }

                            RowLayout {
                                id: advRow
                                anchors.left: advGutter.right
                                anchors.right: parent.right
                                anchors.top: parent.top
                                anchors.leftMargin: Kirigami.Units.smallSpacing * 2
                                anchors.topMargin: Kirigami.Units.smallSpacing
                                spacing: Kirigami.Units.smallSpacing

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 2
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: Kirigami.Units.smallSpacing
                                        Kirigami.Icon {
                                            source: "document-edit-verify"
                                            implicitWidth: Kirigami.Units.iconSizes.small
                                            implicitHeight: Kirigami.Units.iconSizes.small
                                            Layout.alignment: Qt.AlignVCenter
                                            color: advisorRow.severityColor
                                        }
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            text: qsTr("Advisor") +
                                                  (mdel.advisorSeverity.length > 0
                                                   ? " · " + mdel.advisorSeverity.toUpperCase() : "")
                                            elide: Text.ElideRight
                                            font.bold: true
                                            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
                                            color: advisorRow.severityColor
                                            renderType: Text.NativeRendering
                                            verticalAlignment: Text.AlignVCenter
                                        }
                                    }
                                    Controls.Label {
                                        Layout.fillWidth: true
                                        text: mdel.messageText
                                        textFormat: Text.PlainText
                                        wrapMode: Text.Wrap
                                        font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.9))
                                        color: Kirigami.Theme.textColor
                                    }
                                }
                            }
                        }

                        // ---------------- error banner ----------------
                        Rectangle {
                            id: errorBanner
                            visible: mdel.isError
                            anchors.top: parent.top
                            anchors.left: parent.left
                            anchors.leftMargin: mdel.gap
                            anchors.right: parent.right
                            anchors.rightMargin: mdel.gap + mdel.scrollbarReserve
                            implicitHeight: errCol.implicitHeight + mdel.pad
                            radius: Theme.radius.xs
                            color: Kirigami.Theme.negativeBackgroundColor

                            Controls.Label {

id: errCol
text: mdel.messageText
textFormat: Text.PlainText
color: Kirigami.Theme.negativeTextColor
wrapMode: Text.Wrap
anchors.fill: parent
anchors.margins: mdel.pad
// Room for the copy button in the corner.
anchors.rightMargin: mdel.pad + Kirigami.Units.gridUnit * 1.5
}
Controls.ToolButton {
    anchors.top: parent.top
    anchors.right: parent.right
    anchors.margins: mdel.pad / 2
    icon.name: "edit-copy"
    display: Controls.AbstractButton.IconOnly
    implicitWidth: Kirigami.Units.gridUnit * 1.25
    implicitHeight: Kirigami.Units.gridUnit * 1.25
    ToolTip.visible: hovered
    ToolTip.text: qsTr("Copy this error")
    Accessible.name: ToolTip.text
    onClicked: Mgr.copyToClipboard(mdel.messageText)
}
                                }       // errorBanner Rectangle
                            }           // mdel (the bubble body)
                        }               // Component rowBody
                    }                   // delegate Item (shell)
                    }                   // Repeater rowRepeater

                    // The waiting bubble is an INLINE footer row after the transcript:
                    // it participates in contentHeight, so pinToEnd reveals the last
                    // message and the bubble together. (The advisor's notes are ordinary
                    // ROWS in the stream, not a card down here — docs/ADVISOR.md.)
                    //
                    // A tool chip is the progress line only while it is still BOTH labelled
                    // and running: `summary` is the model's one-line framing of the run, but
                    // it stays on the chip after the call completes, so a label alone cannot
                    // stand in for liveness. Either half alone leaves this row to say the
                    // turn is alive — the wait before the first chip has a name, the model
                    // thinking between calls, turns that answer in text only, and an adopted
                    // turn (grouse#62) whose chip has a name while its run is still going.
                    Rectangle {
                        visible: Mgr.prompting &&
                                 !(Mgr.messageModel.lastLive &&
                                   Mgr.messageModel.lastSummary.length > 0)
                        width: list.width
                        height: visible ? waitRow.implicitHeight + Kirigami.Units.smallSpacing : 0
                        color: "transparent"
                        Row {
                            id: waitRow
                            anchors.left: parent.left
                            anchors.leftMargin: Kirigami.Units.largeSpacing * 1.5
                            anchors.verticalCenter: parent.verticalCenter
                            spacing: Kirigami.Units.smallSpacing
                            Rectangle {
                                width: waitInner.implicitWidth + Kirigami.Units.smallSpacing * 2
                                height: waitInner.implicitHeight + Kirigami.Units.smallSpacing
                                radius: 16
                                color: Kirigami.Theme.alternateBackgroundColor
                                border.color: Kirigami.Theme.disabledTextColor
                                border.width: 1
                                Row {
                                    id: waitInner
                                    anchors.centerIn: parent
                                    spacing: Kirigami.Units.smallSpacing
                                    BusyIndicator {
                                        id: busy
                                        width: 18
                                        height: 18
                                        running: Mgr.prompting
                                    }
                                    Controls.Label {
                                        text: {
                                            const base = qsTr("Grouse is working…")
                                            // Debug readout rides on the same label rather than a
                                            // second row, which would shift the bubble's height
                                            // every second while a turn streams.
                                            const diag = (Mgr.debugTools && page.turnDiagText.length > 0)
                                                         ? "  ·  " + page.turnDiagText : ""
                                            return base + diag
                                        }
                                        // PlainText: the diag carries tool/model-supplied text and
                                        // AutoText would parse it as markup.
                                        textFormat: Text.PlainText
                                        opacity: 0.8
                                    }
                                }
                            }
                        }
                    }
                    }                       // Column listColumn
                    }                       // Flickable list

                    // One-click jump back to the bottom when the user has scrolled up.
                    // Visibility reads the same arithmetic the scroll uses (contentY
                    // against contentHeight - height) from the live values; Flickable.atYEnd
                    // is stale after a height change and showed the arrow while the list
                    // sat at its end.
                    Controls.Button {

id: jumpToBottomButton
icon.name: "go-down"
display: Controls.AbstractButton.IconOnly
Accessible.name: qsTr("Jump to the newest message")
                        visible: !page.atEndOfList
                        z: 2
                        anchors.right: parent.right
                        anchors.bottom: parent.bottom
                        anchors.rightMargin: Kirigami.Units.largeSpacing + Kirigami.Units.gridUnit * 1.5
                        anchors.bottomMargin: Kirigami.Units.largeSpacing
                        onClicked: {
                            page.setFollowEnd(true)
                            page.pinToEnd()
                            if (page.scrollSession.length > 0)
                                page.scrollMem[page.scrollSession] = { atEnd: true }
                        }
                    }

                }

                // Pinned MCP-App dock (bottom): same as the top dock, divider on its top
                // edge (dragging up grows it).
                Item {
                    id: bottomDock
                    Layout.fillWidth: true
                    readonly property string appKey: page.pins && page.pins.bottom !== undefined ? page.pins.bottom : ""
                    visible: appKey.length > 0
                    property real ratio: 0.35
                    readonly property real persistedRatio: page.pins && page.pins.bottomRatio !== undefined
                                                            ? page.pins.bottomRatio : 0.35
                    Component.onCompleted: ratio = persistedRatio
                    onPersistedRatioChanged: if (!bottomDrag.active) ratio = persistedRatio
                    Layout.preferredHeight: visible ? Math.round(ratio * pageColumn.height) : 0

                    Rectangle { anchors.fill: parent; color: Kirigami.Theme.alternateBackgroundColor }

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.topMargin: bottomHandle.height
                        spacing: 2
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.leftMargin: Kirigami.Units.smallSpacing
                            Layout.rightMargin: Kirigami.Units.smallSpacing
                            Controls.Label {
                                text: qsTr("Pinned · bottom")
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                color: Kirigami.Theme.disabledTextColor
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                            }
                            Controls.Button { text: qsTr("Unpin"); onClicked: Mgr.unpinApp("bottom") }
                        }
                        Loader {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            active: bottomDock.visible
                            source: "AppView.qml"
                            onLoaded: if (item) item.appKey = bottomDock.appKey
                        }
                    }

                    Rectangle {
                        id: bottomHandle
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.top: parent.top
                        height: 12
                        color: "transparent"
                        Rectangle {
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            height: 1
                            color: Kirigami.Theme.separatorColor ? Kirigami.Theme.separatorColor
                                                                 : Kirigami.Theme.disabledTextColor
                        }
                        Rectangle {
                            anchors.centerIn: parent
                            width: 44
                            height: 5
                            radius: height / 2
                            color: bottomHover.hovered || bottomDrag.active
                                   ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
                            opacity: bottomHover.hovered || bottomDrag.active ? 1 : 0.55
                        }
                        property real lastY: 0
                        HoverHandler { id: bottomHover; cursorShape: Qt.SizeVerCursor }
                        DragHandler {
                            id: bottomDrag
                            target: null
                            onActiveChanged: {
                                if (active) bottomHandle.lastY = centroid.scenePosition.y
                                else Mgr.setPinRatio("bottom", bottomDock.ratio)
                            }
                            onCentroidChanged: if (active) {
                                var y = centroid.scenePosition.y
                                bottomDock.ratio = Math.max(0.15, Math.min(0.85,
                                    bottomDock.ratio - (y - bottomHandle.lastY) / pageColumn.height))
                                bottomHandle.lastY = y
                            }
                        }
                    }
                }

                // Pending file attachments: removable chips above the input. Images
                // show a thumbnail; other files show a generic icon + name.
                Item {
                    id: attachmentsArea
                    Layout.fillWidth: true
                    visible: page.pendingFiles.length > 0

implicitHeight: attachRow.implicitHeight + Kirigami.Units.smallSpacing
// No clip, and a FLOW: this was a plain Row, so on a normal pane the 4th
// chip onwards was clipped off-screen — invisible and impossible to
// remove. Wrapped chips grow the area instead.
Flow {
id: attachRow
                        anchors.fill: parent
                        anchors.topMargin: Kirigami.Units.smallSpacing
                        anchors.leftMargin: Kirigami.Units.smallSpacing
                        anchors.rightMargin: Kirigami.Units.smallSpacing
                        spacing: Kirigami.Units.smallSpacing
                        Repeater {
                            model: page.pendingFiles
                            Rectangle {
                                id: pendingChip
                                height: Kirigami.Units.gridUnit * 3
                                width: (page.isImageFile(modelData) ? 60 : 24)
                                       + 170 + Kirigami.Units.gridUnit * 1.25
                                       + Kirigami.Units.smallSpacing * 5
                                radius: Theme.radius.xs
                                color: Kirigami.Theme.alternateBackgroundColor
                                border.color: Kirigami.Theme.disabledTextColor
                                border.width: 1
                                // Same classification the sent bubble uses, so the chip
                                // you pick is the card you end up seeing: the icon
                                // follows the file's kind and the size is on the line
                                // below, rather than a generic sheet icon and a bare
                                // name. Declared here (not on the Row) because the
                                // children read it as `pendingChip.card`.
                                readonly property var card: page.isImageFile(modelData)
                                    ? ({}) : Mgr.attachmentCard(modelData)
                                Row {
                                    anchors.fill: parent
                                    anchors.margins: Kirigami.Units.smallSpacing
                                    spacing: Kirigami.Units.smallSpacing
                                    Image {
                                        id: thumb
                                        visible: page.isImageFile(modelData)
                                        source: "file://" + modelData
                                        width: 60
                                        height: parent.height
                                        fillMode: Image.PreserveAspectFit
                                    }
                                    Kirigami.Icon {
                                        visible: !page.isImageFile(modelData)
                                        source: page.isImageFile(modelData) ? "" : pendingChip.card.icon
                                        implicitWidth: 24
                                        implicitHeight: 24
                                        anchors.verticalCenter: parent.verticalCenter
                                    }
                                    Column {
                                        width: 170
                                        anchors.verticalCenter: parent.verticalCenter
                                        spacing: 0
                                        Controls.Label {
                                            text: page.fileBaseName(modelData)
                                            width: parent.width
                                            elide: Text.ElideRight
                                        }
                                        Controls.Label {
                                            visible: !page.isImageFile(modelData)
                                            text: page.isImageFile(modelData) ? "" : pendingChip.card.subtitle
                                            width: parent.width
                                            elide: Text.ElideRight
                                            opacity: 0.7
                                            font.pixelSize: Math.max(10, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.8))
                                        }
                                    }
                                    Controls.Button {
                                        id: removeThumb
                                        width: Kirigami.Units.gridUnit * 1.25
                                        height: parent.height
                                        text: "✕"
                                        flat: true
                                        onClicked: page.removePendingFile(index)
                                    }
                                }
                            }
                        }
                    }
                }

                // Parked messages: one card each, sliding up above the input bar. A send while a
                // turn runs PARKS — it does not steer — because a steer REDIRECTS the reply being
                // written, which has to be this card's button and not a side effect of send.
                Column {
                    id: queuedArea
                    Layout.fillWidth: true
                    Layout.leftMargin: Kirigami.Units.largeSpacing
                    Layout.rightMargin: Kirigami.Units.largeSpacing
                    Layout.topMargin: Kirigami.Units.smallSpacing
                    // Keep the parked card off the composer below: pageColumn and
                    // chatBody have zero spacing, so without this the card's border
                    // touched the input bar (grouse#113). Mirrors the top gap.
                    Layout.bottomMargin: Kirigami.Units.smallSpacing
                    spacing: Kirigami.Units.smallSpacing
                    visible: queuedRepeater.count > 0
                    // No container-level slide here: `implicitHeight` is READ-ONLY, and a
                    // Behavior on it is rejected with "Invalid property assignment", which
                    // takes the whole ChatPage down (every chat renders empty). Each card
                    // already animates its own entry (opacity + translate) below, which is
                    // the effect this line was after.

                    Repeater {
                        id: queuedRepeater
                        model: Mgr.queuedSends
                        // Ids only ever move forward, so the seen-set can be dropped whole once
                        // nothing is queued (it exists purely to suppress a repeat slide).
                        onCountChanged: if (count === 0) page.queuedSeen = ({})
                        delegate: Item {
                            id: queuedSlot
                            width: queuedArea.width
                            height: queuedCard.height

                            Rectangle {
                                id: queuedCard
                                width: parent.width
                                // Height follows the column, whose own implicit height already
                                // accounts for the wrapped text at this width and the margins.
                                height: queuedCol.implicitHeight + GrouseTheme.spacing.s4
                                radius: GrouseTheme.radius.md
                                color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                                               Kirigami.Theme.textColor.b, page.queuedCardFillAlpha)
                                border.color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                                                      Kirigami.Theme.textColor.b, page.queuedCardBorderAlpha)
                                opacity: 0
                                // A translate (not y) so the slide never disturbs the Column's
                                // own layout slot — the card moves, the space is already there.
                                transform: Translate { id: queuedSlide; y: 0 }
                                // A Repeater rebuilds EVERY delegate whenever the model is
                                // republished — i.e. on any queue change — so only a genuinely new
                                // card may slide; the ones already on screen settle in place.
                                Component.onCompleted: {
                                    if (page.queuedSeen[modelData.id]) {
                                        queuedCard.opacity = 1
                                    } else {
                                        page.queuedSeen[modelData.id] = true
                                        queuedEnter.start()
                                    }
                                }

                                ParallelAnimation {
                                    id: queuedEnter
                                    NumberAnimation {
                                        target: queuedCard; property: "opacity"
                                        from: 0; to: 1; duration: 140
                                    }
                                    NumberAnimation {
                                        target: queuedSlide; property: "y"
                                        from: queuedCard.height; to: 0
                                        duration: 220; easing.type: Easing.OutCubic
                                    }
                                }

                                // Three bands, not one row: the message gets the card's full
                                // width (it used to share a RowLayout with the buttons, which is
                                // why it broke off mid-sentence under the Steer button), the
                                // header says what the card IS, and the actions sit out of the
                                // reading path.
                                ColumnLayout {
                                    id: queuedCol
                                    anchors.fill: parent
                                    anchors.margins: GrouseTheme.spacing.s2
                                    spacing: Kirigami.Units.smallSpacing

                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: Kirigami.Units.smallSpacing

                                        Rectangle {
                                            radius: height / 2
                                            color: Qt.rgba(Kirigami.Theme.highlightColor.r,
                                                           Kirigami.Theme.highlightColor.g,
                                                           Kirigami.Theme.highlightColor.b,
                                                           page.queuedBadgeFillAlpha)
                                            implicitWidth: queuedTag.implicitWidth + Kirigami.Units.smallSpacing * 2
                                            implicitHeight: queuedTag.implicitHeight + Kirigami.Units.smallSpacing * 0.5
                                            Controls.Label {
                                                id: queuedTag
                                                anchors.centerIn: parent
                                                text: modelData.steering === true
                                                      ? qsTr("Steering") : qsTr("Queued")
                                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.8
                                                font.bold: true
                                            }
                                        }
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            text: page.queuedNote(modelData.attachments, modelData.steering)
                                            opacity: 0.7
                                            elide: Text.ElideRight
                                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                                        }
                                        Controls.ToolButton {
                                            icon.name: "window-close"
                                            display: Controls.AbstractButton.IconOnly
                                            implicitWidth: Kirigami.Units.gridUnit * 1.5
                                            implicitHeight: Kirigami.Units.gridUnit * 1.5

                                            // A steering message is already in the running turn,
                                            // so the card cannot unsend it (grouse#54).
                                            enabled: modelData.steering !== true
                                            onClicked: Mgr.cancelQueued(modelData.id)
                                            ToolTip.visible: hovered
                                            ToolTip.text: modelData.steering === true
                                                          ? qsTr("This message has been steered into the running turn")
                                                          : qsTr("Discard this queued message")
                                            Accessible.name: ToolTip.text
                                        }
                                    }

                                    Controls.Label {
                                        Layout.fillWidth: true
                                        text: modelData.text.length > 0 ? modelData.text : qsTr("Attachment")
                                        textFormat: Text.PlainText
                                        wrapMode: Text.Wrap
                                        // Three lines, then an ellipsis: enough to recognise the
                                        // message without the card pushing the composer down.
                                        maximumLineCount: 3
                                        elide: Text.ElideRight
                                    }

                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: Kirigami.Units.smallSpacing
                                        Item { Layout.fillWidth: true }
                                        Controls.BusyIndicator {
                                            // A steer is in the air: the card stays (grouse#54), so
                                            // it needs to SAY so rather than look untouched until the
                                            // text appears in the transcript.
                                            visible: modelData.steering === true
                                            running: modelData.steering === true
                                            Layout.preferredWidth: 16
                                            Layout.preferredHeight: 16
                                            Layout.alignment: Qt.AlignVCenter
                                        }
                                        Controls.Label {
                                            visible: modelData.steering === true
                                            text: qsTr("steering…")
                                            color: Kirigami.Theme.disabledTextColor
                                            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.85))
                                        }
                                        Controls.Button {
                                            visible: page.gooseSupported
                                            text: qsTr("Steer")
                                            icon.name: "media-playback-start"
                                            display: Controls.AbstractButton.TextBesideIcon
                                            // A steer carries text only, so a message with an
                                            // attachment can never be promoted — it keeps waiting
                                            // rather than losing its file silently. A second tap
                                            // must not steer the same text twice.
                                            enabled: page.canSteer && modelData.attachments <= 0
                                                     && modelData.steering !== true
                                            onClicked: Mgr.steerQueued(modelData.id)
                                            ToolTip.visible: hovered
                                            ToolTip.text: modelData.steering === true
                                                          ? qsTr("This steer is waiting for the turn to take it")
                                                          : modelData.attachments > 0
                                                            ? qsTr("A steer carries text only — this message keeps its attachment and waits for the turn to end.")
                                                            : qsTr("Redirect the running turn: it answers this instead")
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

            }

            ChatSidePanel {
                id: sidePanel
                SplitView.preferredWidth: Mgr.sidePanelWidth()
                SplitView.minimumWidth: 260
                SplitView.maximumWidth: 560
                SplitView.fillHeight: true
                visible: page.sidePanelOpen
                onCloseRequested: page.sidePanelOpen = false
                onClearRequested: page.clearRequested()
            }
        }

        // input bar. Buttons and the text entry share one height so the bar
        // reads as a single control row instead of a tall box flanked by
        // short buttons. The provider/model strip sits under the input line.
        Rectangle {
            id: inputBar
            Layout.fillWidth: true
            implicitHeight: inputCol.implicitHeight + Kirigami.Units.smallSpacing * 2
            color: Kirigami.Theme.alternateBackgroundColor

            ColumnLayout {
                id: inputCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    id: inputRow
                    Layout.fillWidth: true
                    // One uniform gap for the whole row: every control below
                    // uses the same 4px side padding, so glyph-to-glyph spacing
                    // is 4+4+4 — no column can drift out of alignment.
                    spacing: 4

                    Controls.Button {
                        id: modePill
                        visible: Mgr.wireUpForCurrentChat
                        // preferredWidth is NOT a floor in a layout: when the row runs out of
                        // space every shrinkable item gives, and a Button gives by clipping its
                        // own label. Pinning the minimum to the implicit size is what makes the
                        // TEXT FIELD the thing that gives instead (see chatInput below).
                        Layout.preferredWidth: implicitWidth
                        Layout.minimumWidth: implicitWidth
                        Layout.alignment: Qt.AlignVCenter
                        icon.name: "tools-wizard"
                        text: page.modePrettyName(page.currentMode())
                        display: Controls.AbstractButton.TextBesideIcon
                        // 0/4: flush glyph start, one 4px step to the attach icon.
                        leftPadding: 0
                        rightPadding: 4
                        background: Rectangle {
                            radius: height / 2
                            color: modePill.hovered ? Kirigami.Theme.highlightColor : Kirigami.Theme.alternateBackgroundColor
                            border.color: Kirigami.Theme.disabledTextColor
                            border.width: 1
                            opacity: modePill.hovered ? 0.5 : 1
                        }
                        onClicked: modeMenu.popup()

                        Controls.Menu {
                            // Comfortable outer margins: the stock popup padding sat the
                            // first and last items almost flush with the border.
                            leftPadding: Kirigami.Units.smallSpacing * 2
                            rightPadding: Kirigami.Units.smallSpacing * 2
                            topPadding: Kirigami.Units.smallSpacing
                            bottomPadding: Kirigami.Units.smallSpacing
                            id: modeMenu
                            Instantiator {
                                model: page.modeChoices()
                                Controls.MenuItem {
                                    text: modelData.name
                                    onTriggered: Mgr.setConfigOption("mode", modelData.value)
                                }
                            }
                        }
                    }

                    Controls.Button {
                        id: attachButton
                        visible: Mgr.features && Mgr.grouseTools && Mgr.wireUpForCurrentChat && page.gooseSupported
                        // Boxed (bordered) but snug: the 4px side paddings match the
                        // mode pill's, so the drawn box is ~24px on a 16px glyph.
                        Layout.preferredWidth: implicitWidth
                        Layout.minimumWidth: implicitWidth
                        Layout.alignment: Qt.AlignVCenter
                        icon.name: "mail-attachment"
                        display: Controls.AbstractButton.IconOnly
                        Accessible.name: qsTr("Attach files")
                        leftPadding: 4
                        rightPadding: 4
                    ToolTip.visible: hovered
                    ToolTip.text: qsTr("Attach files")
                    // Native KDE file picker (any file type) via the Manager.
                    onClicked: if (page.gooseSupported)
                        page.addPendingFiles(Mgr.pickAttachmentFiles())
                }

                Controls.TextArea {
                    id: chatInput
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    // The field is the only item in this row that may shrink: the buttons pin
                    // their minimum to their own label, so the deficit lands here. 120 was a
                    // floor wide enough that the row could NOT absorb it — at a narrow chat
                    // pane the row overflowed instead and the Send button was drawn off the
                    // edge ("Se"), which reads as a broken button rather than a tight window.
                    Layout.minimumWidth: Kirigami.Units.gridUnit * 3
                    placeholderText: Mgr.prompting
                                     ? qsTr("Queue a message…")
                                     : qsTr("Message Goose…")
                    wrapMode: TextEdit.Wrap
                    focus: true
                    // 6px text inset inside the border, so attach→field and
                    // field→Send read as the same ~10px step.
                    leftPadding: 6
                    rightPadding: 6
                    onTextChanged: page.updateSlashPopup()

Keys.onPressed: (event) => {
    // The popup owns Up/Down/Escape/Enter/Tab while it is open: Enter used to
    // send the half-typed command ("/scr") and dismiss the hint instead of
    // completing "/screenshot".
    if (slashPopup.visible && page.slashMatches.length > 0) {
        const n = page.slashMatches.length
        if (event.key === Qt.Key_Down) {
            page.slashIndex = (page.slashIndex + 1) % n
            event.accepted = true
            return
        }
        if (event.key === Qt.Key_Up) {
            page.slashIndex = (page.slashIndex + n - 1) % n
            event.accepted = true
            return
        }
        if (event.key === Qt.Key_Escape) {
            slashPopup.close()
            event.accepted = true
            return
        }
        if ((event.key === Qt.Key_Return || event.key === Qt.Key_Tab)
                && !(event.modifiers & Qt.ShiftModifier)) {
            page.pickSlashCommand(page.slashMatches[page.slashIndex])
            event.accepted = true
            return
        }
    }
    if (event.key === Qt.Key_Return && !(event.modifiers & Qt.ShiftModifier)) {
                            page.send()
                            event.accepted = true
                            return
                        }
                        // Ctrl+V that carries an image (a screenshot, or an image file copied
                        // in the file manager) attaches it instead of inserting a path or
                        // silently doing nothing — a TextArea has no image paste of its own.
                        // Anything else falls through to its normal text paste, so only accept
                        // when something was actually attached.
                        if (event.key === Qt.Key_V && (event.modifiers & Qt.ControlModifier)) {
                            if (page.gooseSupported
                                    && page.addPendingFiles(Mgr.clipboardAttachmentFiles()))
                                event.accepted = true
                        }
                    }
                }

                Controls.Button {
                    id: sendButton
                    // "Stop" is wider than "Send", so the floor is the implicit width of
                    // whatever it is currently saying — never the gridUnit multiple, which is
                    // only the comfortable size.
                    Layout.preferredWidth: Math.max(Kirigami.Units.gridUnit * 3, implicitWidth)
                    Layout.minimumWidth: implicitWidth
                    Layout.alignment: Qt.AlignVCenter
                    text: Mgr.prompting ? qsTr("Stop") : qsTr("Send")
                    onClicked: Mgr.prompting ? Mgr.cancelTurn() : page.send()
                }
                }

                // Chat provider + model drop-downs, always visible under the
                // input line (the old header ComboBoxes were gated behind
                // width >= 900 and the pill replacement's menu never popped).
                // Session-scoped: changing applies to this chat and is
                // re-applied on reopen (AcpClient::applyDesired).
                RowLayout {
                    id: providerStrip
                    Layout.fillWidth: true
                    // Gated on the SESSION's own options, not on the main wire: a roam
                    // chat carries its provider/model options over its peer connection,
                    // so `Mgr.online` (the main WebSocket) hid the whole bar there even
                    // though the chat had a working model.
                    visible: page.providerChoices.length > 0 || page.modelChoices.length > 0
                             || page.booleanOptions.length > 0
                    spacing: Kirigami.Units.smallSpacing

                    // One button, one sheet (grouse#52). The stacked provider/model
                    // combos meant two popups and a guess about which provider carries
                    // which model; this shows both as one answer and opens the
                    // list-first picker. The effort segment lives inside it, with the
                    // model it applies to, and is also summarised here.
                    Controls.Button {
                        id: modelButton
                        Layout.maximumWidth: 360
                        text: page.modelButtonText()
                        display: Controls.AbstractButton.TextBesideIcon
                        icon.name: "preferences-system-network"
                        onClicked: modelPicker.open()
                        ToolTip.visible: hovered
                        ToolTip.text: qsTr("Provider, model and thinking effort for this chat")
                    }
                    Item { Layout.fillWidth: true }

                    // Compaction reports HERE rather than over the transcript: it is a fact
                    // about the window the donut beside it measures, and the row it used to
                    // own was chrome above the conversation.
                    BusyIndicator {
                        visible: Mgr.compacting
                        running: Mgr.compacting
                        Layout.preferredWidth: 14
                        Layout.preferredHeight: 14
                        Layout.alignment: Qt.AlignVCenter
                    }
                    Controls.Label {
                        visible: Mgr.compacting
                        text: Mgr.compactionStatus ? Mgr.compactionStatus : qsTr("Compacting…")
                        opacity: 0.8
                        elide: Text.ElideRight
                        Layout.maximumWidth: 200
                        font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                    }

                    // The context monitor: a donut whose ring is how full the window is,
                    // with the same reading beside it. Tapping either opens the panel's
                    // Context section — the number is only half the story, and what FILLS
                    // the window is the question a near-full ring raises.
                    RowLayout {
                        id: contextChip
                        visible: !Mgr.compacting && Mgr.contextSize > 0
                        spacing: Theme.spacing.s1
                        Layout.alignment: Qt.AlignVCenter
                        ContextRing {
                            Layout.preferredWidth: 16
                            Layout.preferredHeight: 16
                            percent: page.contextPercent()
                        }
                        Controls.Label {
                            text: page.contextPercent() + "%"
                            color: page.contextPercent() >= 90 ? Kirigami.Theme.negativeTextColor
                                                               : Kirigami.Theme.disabledTextColor
                            font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
                            renderType: Text.NativeRendering
                        }
                        // One target for the ring AND the number: two handlers for one
                        // gesture is how a click lands twice.
                        TapHandler {
                            onTapped: page.showContextPanel()
                        }
                        HoverHandler {
                            id: contextHover
                            cursorShape: Qt.PointingHandCursor
                        }
                        ToolTip.visible: contextHover.hovered
                        ToolTip.text: page.formatContext() + "\n" + qsTr("What fills the window")
                    }


// The ONE status line. It used to appear twice — here and under the chat
// title — both in disabled grey, clipped mid-sentence and unselectable
// (reported 2026-11-30). Errors take the negative colour; the tooltip
// carries the untruncated text.
Controls.Label {
    id: statusLabel
    text: Mgr.status
    color: page.isErrorStatus() ? Kirigami.Theme.negativeTextColor
                                : Kirigami.Theme.disabledTextColor
    font.pixelSize: Math.max(11, Math.round(Kirigami.Theme.defaultFont.pixelSize * 0.82))
    renderType: Text.NativeRendering
    elide: Text.ElideRight
    Layout.maximumWidth: page.width * 0.4
    ToolTip.visible: statusHover.hovered && statusLabel.truncated
    ToolTip.text: Mgr.status
    HoverHandler { id: statusHover }
}
                }
            }

            // Slash-command autocomplete popup floating above the input row.
            // QQC2 popups position via x/y relative to the parent item, not anchors.
            Controls.Popup {
                id: slashPopup
                x: inputRow.x
                y: -slashPopup.height - Kirigami.Units.smallSpacing
                width: Math.min(320, page.width * 0.5)
                padding: Kirigami.Units.smallSpacing
                closePolicy: Controls.Popup.CloseOnEscape | Controls.Popup.CloseOnPressOutside

                Column {
                    id: slashCol
                    width: parent.width
                    spacing: 2
                    Repeater {
                        model: page.slashMatches
                        Controls.Button {
                            width: slashCol.width
                            height: modelData.description.length > 0 ? 46 : 28
                            flat: true
                            highlighted: index === page.slashIndex
                            onClicked: page.pickSlashCommand(modelData)
                            contentItem: Column {
                                spacing: 1
                                width: parent.width
                                Controls.Label {
                                    text: "/" + modelData.name
                                        + (modelData.hint.length > 0 ? " " + modelData.hint : "")
                                    elide: Text.ElideRight
                                    width: parent.width
                                }
                                Controls.Label {
                                    visible: modelData.description.length > 0
                                    text: modelData.description
                                    opacity: 0.65
                                    font: Kirigami.Theme.smallFont
                                    elide: Text.ElideRight
                                    width: parent.width
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Fullscreen viewer for an inline chat image (tap-to-expand). Parented to
    // Overlay so it covers the window rather than the bubble; a click or
    // Escape dismisses it.
    Controls.Popup {
        id: imageViewer
        property string image: ""
        parent: Overlay.overlay
        width: parent ? parent.width : 0
        height: parent ? parent.height : 0
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape

        background: Rectangle { color: Qt.rgba(0, 0, 0, 0.92) }

        contentItem: Item {
            Image {
                id: viewerImage
                anchors.fill: parent
                fillMode: Image.PreserveAspectFit
                source: imageViewer.image
                asynchronous: true
            }
            Shortcut {
                sequence: "Escape"
                enabled: imageViewer.visible
                onActivated: imageViewer.close()
            }
            Controls.Label {
                visible: viewerImage.status === Image.Ready
                text: qsTr("Click anywhere to close")
                anchors.bottom: parent.bottom
                anchors.horizontalCenter: parent.horizontalCenter
                anchors.margins: Kirigami.Units.largeSpacing
                color: Kirigami.Theme.highlightedTextColor
                opacity: 0.7
            }
            MouseArea { anchors.fill: parent; onClicked: imageViewer.close() }
        }
    }

    // The core's pin refusal is terminal for that dial: reconnecting with the
    // OLD pin would be refused again. The only way forward is a deliberate
    // clear, and the copy says why the user must check the card elsewhere first.
    Controls.Dialog {
        id: pinRefusalDialog
        parent: Overlay.overlay
        title: qsTr("Roam card pin refused")
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape
        width: Math.min(560, Math.max(320, page.width - 32))
        height: Math.min(560, refusalColumn.implicitHeight + 2 * padding)
        padding: Kirigami.Units.largeSpacing
        property var refusal: Mgr.roamPinRefusal

        contentItem: ColumnLayout {
            id: refusalColumn
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                text: qsTr("The card a roam peer presented changed. The core refused the dial; nothing was enrolled.") + "\n"
                      + (pinRefusalDialog.refusal.message || "")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: !!pinRefusalDialog.refusal.peer
                text: qsTr("Peer: %1").arg(pinRefusalDialog.refusal.peer || "")
                textFormat: Text.PlainText
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: !!pinRefusalDialog.refusal.pinned
                text: qsTr("Pinned: %1").arg(pinRefusalDialog.refusal.pinned || "")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: !!pinRefusalDialog.refusal.got
                text: qsTr("Presented: %1").arg(pinRefusalDialog.refusal.got || "")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Controls.Label {
                text: qsTr("Only clear this if you verified the new card with the peer out of band (call, in person, another trusted channel). The next dial then pins whatever card it sees.")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Controls.TextField {
                id: pinConfirm
                Layout.fillWidth: true
                placeholderText: qsTr("Type the peer label to confirm")
                enabled: !!pinRefusalDialog.refusal.peer
            }
        }
        footer: RowLayout {
            Layout.margins: Kirigami.Units.smallSpacing
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Keep pin")
                flat: true
                onClicked: {
                    Mgr.dismissRoamPinRefusal()
                    pinRefusalDialog.close()
                }
            }
            Controls.Button {
                text: qsTr("Clear pin & reconnect")
                enabled: !!pinRefusalDialog.refusal.peer
                         && pinConfirm.text.trim() === pinRefusalDialog.refusal.peer
                onClicked: {
                    const peer = pinRefusalDialog.refusal.peer
                    if (Mgr.clearRoamCardPin(peer, pinConfirm.text)) {
                        pinRefusalDialog.close()
                        Mgr.redialRoamPeer(peer)
                    }
                }
            }
        }
        onClosed: Mgr.dismissRoamPinRefusal()
    }

    // The management row per peer: full fingerprint available as a tooltip,
    // typed-label confirmation on the Clear button (no one-click re-enroll).
    Controls.Dialog {
        id: roamPinDialog
        objectName: "roamPinDialog"
        parent: Overlay.overlay
        title: page.roamPinPeer.length > 0
               ? qsTr("Roam card — %1").arg(page.roamPinPeer)
               : qsTr("Pinned roam cards")
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape | Controls.Popup.CloseOnPressOutside
        width: Math.min(600, Math.max(320, page.width - 32))
        height: Math.min(560, pinsColumn.implicitHeight + 2 * padding)
        padding: Kirigami.Units.largeSpacing

        contentItem: ColumnLayout {
            id: pinsColumn
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                text: page.roamPinPeer.length > 0
                      ? qsTr("The card fingerprint pinned for %1 is checked on every reconnect. Clearing it makes the NEXT dial enroll a new card — verify it out of band first.").arg(page.roamPinPeer)
                      : qsTr("Each peer's card is pinned on first dial and checked on every reconnect. Clearing a pin makes the NEXT dial enroll a new card — verify it out of band first.")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Controls.Label {
                visible: page.shownRoamPinRows.length === 0
                text: page.roamPinPeer.length > 0
                      ? qsTr("No card pin is stored for %1 yet — the next successful dial will pin it.").arg(page.roamPinPeer)
                      : qsTr("No peers have been pinned yet.")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Repeater {
                model: page.shownRoamPinRows
                delegate: Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: rowLayout.implicitHeight + 2 * Kirigami.Units.smallSpacing
                    color: Kirigami.Theme.alternateBackgroundColor
                    radius: Theme.radius.sm
                    ColumnLayout {
                        id: rowLayout
                        anchors.fill: parent
                        anchors.margins: Kirigami.Units.smallSpacing
                        spacing: 2
                        Controls.Label {
                            text: modelData.peer
                            textFormat: Text.PlainText
                            font.weight: Font.DemiBold
                            Layout.fillWidth: true
                        }
                        Controls.Label {
                            text: modelData.short
                            textFormat: Text.PlainText
                            ToolTip.visible: hover.hovered
                            ToolTip.text: modelData.fingerprint
                            Layout.fillWidth: true
                            HoverHandler { id: hover }
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            Controls.TextField {
                                id: clearConfirm
                                Layout.fillWidth: true
                                placeholderText: qsTr("Type %1 to clear").arg(modelData.peer)
                            }
                            Controls.Button {
                                text: qsTr("Clear pin")
                                enabled: clearConfirm.text.trim() === modelData.peer
                                onClicked: {
                                    if (Mgr.clearRoamCardPin(modelData.peer, clearConfirm.text))
                                        page.refreshRoamPins()
                                }
                            }
                        }
                    }
                }
            }
        }
        footer: RowLayout {
            Layout.margins: Kirigami.Units.smallSpacing
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Close")
                flat: true
                onClicked: roamPinDialog.close()
            }
        }
    }

    // A name-substring guess at whether the model takes images (the phone's rule,
    // kept identical so both clients warn about the same models). It is wrong in both
    // directions — that is why the user's own past answer for the model overrides it.
    function isLikelyVisionModel(m) {
        const s = String(m || "").toLowerCase()
        const hints = ["gemini", "claude", "gpt-4o", "gpt-4.1", "gpt-5", "o3", "o4-",
                       "llava", "vision", "-vl", "qwen2-vl", "qwen2.5-vl", "qwen3-vl",
                       "pixtral", "minicpm", "internvl", "gemma-3", "gemma3", "mmproj",
                       "molmo", "phi-3.5-vision", "phi-4-multimodal", "llama-3.2"]
        for (let i = 0; i < hints.length; i++)
            if (s.indexOf(hints[i]) >= 0) return true
        return false
    }
    function currentModelValue() {
        const m = page.findOption("model")
        return m ? m.currentValue : ""
    }
    /// Set while the vision warning is up: the snapshot the user is confirming.
    property var pendingVisionSend: null

    function send() {
        const t = chatInput.text
        const files = []
        for (let i = 0; i < page.pendingFiles.length; i++) {
            const path = page.pendingFiles[i]
            // Non-image uploads are Goose-only. Image blocks and text-only
            // prompts remain ordinary ACP, even after a capability change.
            if (page.gooseSupported || page.isImageFile(path))
                files.push(path)
        }
        if (t.trim().length === 0 && files.length === 0) return
        // Sending images to a model that does not take them HANGS the session (LocalAI
        // without an mmproj), so ask first — but only once per model: a remembered yes
        // is a human answer, and this heuristic is only a guess (Android parity).
        const model = page.currentModelValue()
        var hasImage = false
        for (var i = 0; i < files.length; i++)
            if (page.isImageFile(files[i])) hasImage = true
        if (hasImage && model.length > 0 && !page.isLikelyVisionModel(model)
                && !Mgr.visionOk(model)) {
            page.pendingVisionSend = { text: t, files: files }
            visionWarnDialog.open()
            return
        }
        page.commitSend(t, files)
    }
    /// Snapshot, then EMPTY THE BOX, then send (grouse#53) — the old order left the
    /// text sitting in the composer for the whole send, so it looked unsubmitted and
    /// the next press landed on Stop. The send itself runs on the core worker now.
    function commitSend(t, files) {
        chatInput.clear()
        page.pendingFiles = []
        draftText[scrollSession] = ""
        draftFiles[scrollSession] = []
        Mgr.sendPrompt(t, files)
        chatInput.focus = true
        // Sending means the user wants to be at the bottom to see the reply — and the new
        // row plus the waiting bubble both change the content height after the jump.
        page.setFollowEnd(true)
        page.pinToEnd()
    }
    function resetInput() {
        Mgr.newChat()
        chatInput.clear()
        chatInput.focus = true
    }
}
