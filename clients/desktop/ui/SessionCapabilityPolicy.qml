import QtQuick

// Sidebar actions belong to the session being acted on, not to whichever chat
// happens to be displayed. The facade query resolves roam:<peer>:<id> to that
// peer's endpoint; an empty id selects Main. Keep the old displayed-endpoint
// rules only for facades which predate that query (including QML test stubs).
QtObject {
    id: policy

    property var facade
    property var displayedCapabilities
    property bool roamSessionActive: false
    property string currentRoamPeer: ""

    function peerForSession(sessionId) {
        const id = String(sessionId || "")
        if (id.indexOf("roam:") !== 0) return ""
        const rest = id.substring(5)
        const colon = rest.indexOf(":")
        return colon > 0 ? rest.substring(0, colon) : ""
    }

    function capabilitiesForSession(sessionId) {
        if (facade === undefined || facade === null
                || typeof facade.capabilitiesForSession !== "function")
            return undefined
        return facade.capabilitiesForSession(sessionId)
    }

    function gooseSupported(sessionId) {
        // This read is intentional: menu visibility bindings re-evaluate when
        // endpoint readiness changes, even if the target session id is unchanged.
        const legacyCapabilities = displayedCapabilities
        const legacyGooseSupported = legacyCapabilities === undefined
            ? true : legacyCapabilities.goose_support === true
        const capabilities = capabilitiesForSession(sessionId)
        if (capabilities !== undefined)
            return capabilities.goose_support === true

        const peer = peerForSession(sessionId)
        if (peer.length > 0)
            return currentRoamPeer === peer && legacyGooseSupported
        return !roamSessionActive && legacyGooseSupported
    }

    function deleteSupported(sessionId) {
        const legacyCapabilities = displayedCapabilities
        const capabilities = capabilitiesForSession(sessionId)
        if (capabilities !== undefined)
            return capabilities.session_delete === true

        const peer = peerForSession(sessionId)
        const supported = peer.length > 0
            ? currentRoamPeer === peer : !roamSessionActive
        return supported && (legacyCapabilities === undefined
                || legacyCapabilities.session_delete === true)
    }

    function gooseSupportedForPeer(label) {
        const legacyCapabilities = displayedCapabilities
        const legacyGooseSupported = legacyCapabilities === undefined
            ? true : legacyCapabilities.goose_support === true
        // An empty label is the Main-wire case used by older callers.
        if (label.length === 0)
            return currentRoamPeer === label && legacyGooseSupported

        // A synthetic id resolves the registered peer without opening a chat.
        const capabilities = capabilitiesForSession("roam:" + label + ":")
        if (capabilities !== undefined)
            return capabilities.goose_support === true
        return currentRoamPeer === label && legacyGooseSupported
    }
}
