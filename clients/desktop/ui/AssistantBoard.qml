// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import Grouse 1.0

/// The board pinned above the Assistant chat: ONE slim line by default (what needs him,
/// what is in progress, what is waiting on others, and "All"). Clicking the line lists
/// the rows that need him; "All" opens the full list. The rules match the phone's
/// `needsYou` / `boardSummary` / `boardLine` (AssistantBoard.kt).
Rectangle {
    id: board
    objectName: "assistantBoard"
    property bool expanded: false
    readonly property bool gooseSupported: Mgr.endpointCapabilities === undefined
            ? true : Mgr.endpointCapabilities.goose_support === true

    readonly property int duePastDays: 2
    readonly property int dueAheadDays: 3

    /// `due_at` as a local calendar day in ms (midnight), or NaN.
    function dueDay(iso) {
        if (!iso)
            return NaN
        const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso)
        if (!m)
            return NaN
        return new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])).getTime()
    }

    /// A row needs him now when it asks him something (an open decision), has his reply
    /// ready (current prepared work), or falls due within a few days of `todayMs`.
    function needsYou(row, todayMs) {
        if (row.decision && row.decision.state === "open")
            return true
        const p = row.prepared
        if (p && p.state === "ready" && !p.stale)
            return true
        const due = dueDay(row.dueAt || "")
        if (isNaN(due))
            return false
        const day = 24 * 3600 * 1000
        return due >= todayMs - duePastDays * day && due <= todayMs + dueAheadDays * day
    }

    function today() {
        const d = new Date()
        return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()
    }

    function yourCall() {
        const out = []
        const rows = Mgr.myDayOpen
        const t = today()
        for (let i = 0; i < rows.length; i++)
            if (!Mgr.rowSnoozed(rows[i]) && !(rows[i].waitingSince || "") && needsYou(rows[i], t))
                out.push(rows[i])
        return out
    }
    function waiting() {
        let n = 0
        const rows = Mgr.myDayOpen
        for (let i = 0; i < rows.length; i++)
            if (!Mgr.rowSnoozed(rows[i]) && (rows[i].waitingSince || ""))
                n++
        return n
    }
    function working() {
        let n = 0
        const rows = Mgr.myDayHanded
        for (let i = 0; i < rows.length; i++)
            if (rows[i].state === "running" || rows[i].state === "review")
                n++
        return n
    }
    /// The one line: only the groups that have something in them.
    function line(call, work, wait) {
        const parts = []
        if (call > 0) parts.push(qsTr("%1 need you").arg(call))
        if (work > 0) parts.push(qsTr("%1 in progress").arg(work))
        if (wait > 0) parts.push(qsTr("%1 waiting on others").arg(wait))
        return parts.length === 0 ? qsTr("Nothing needs you") : parts.join(" · ")
    }

    readonly property var callRows: yourCall()
    readonly property int workingCount: working()
    readonly property int waitingCount: waiting()
    readonly property string summary: line(callRows.length, workingCount, waitingCount)

    onVisibleChanged: if (visible && board.gooseSupported) Mgr.refreshTasks()
    implicitHeight: col.implicitHeight
    radius: 6
    color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                   Kirigami.Theme.textColor.b, 0.04)

    ColumnLayout {
        id: col
        anchors.left: parent.left
        anchors.right: parent.right
        spacing: 0

        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                objectName: "boardLine"
                Layout.fillWidth: true
                text: board.summary
                elide: Text.ElideRight
                font.weight: board.callRows.length > 0 ? Font.Medium : Font.Normal
                color: board.callRows.length > 0 ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                MouseArea {
                    anchors.fill: parent
                    enabled: board.callRows.length > 0
                    cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                    onClicked: board.expanded = !board.expanded
                }
            }
            Controls.ToolButton {
                visible: board.callRows.length > 0
                icon.name: board.expanded ? "go-up" : "go-down"
                onClicked: board.expanded = !board.expanded
            }
            Controls.ToolButton {
                objectName: "boardAll"
                visible: board.gooseSupported
                text: qsTr("All")
                onClicked: if (board.gooseSupported) Mgr.openMyDay()
            }
        }

        Repeater {
            model: board.expanded && board.gooseSupported ? board.callRows.slice(0, 3) : []
            delegate: Controls.ItemDelegate {
                objectName: "boardRow"
                readonly property var row: modelData
                Layout.fillWidth: true
                text: String(modelData.title || "")
                onClicked: if (board.gooseSupported)
                    Mgr.discussItem(modelData.id, modelData.title || "", modelData.thread || "")
            }
        }
    }
}
