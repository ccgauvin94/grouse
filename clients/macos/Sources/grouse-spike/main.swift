// grouse-spike — the macOS de-risking CLI.
//
// It exists to answer ONE question before anyone writes a SwiftUI app: does the core,
// through the uniffi Swift bindings, connect, list sessions, replay a transcript and take
// a prompt on a real Mac? If this runs, the app is a known quantity (the phases in
// clients/macos/README.md hold). If it does not, the failure is here, cheap, instead of a
// month into a UI.
//
// It is deliberately a CLI with environment configuration: no settings UI, no storage, no
// persistence. Nothing here is meant to survive into the app — what it proves is the
// binding boundary, which the app then uses the same way.
//
//   GROUSE_HOST=goose.gauvin.id GROUSE_PORT=443 GROUSE_KEY=… ./.build/debug/grouse-spike
//   … GROUSE_TLS=0 GROUSE_CWD=/home/colin                    # a plain-ws dev host
//   … GROUSE_PEER=laptop                                     # also try a roam peer
//   … --no-send                                             # stop before prompting

import Foundation
import GrouseCore

// MARK: - Thread-safe view of what the core pushed

/// `CoreListener` is `AnyObject, Sendable`, and every callback arrives on the CORE's
/// runtime thread — never the one this CLI reads from. So the state is behind a lock and
/// the class is marked `@unchecked Sendable`: the lock is the invariant.
final class Buffer: CoreListener, @unchecked Sendable {
    private let lock = NSLock()

    private var _status = "unknown"
    private var _sessions: [SessionSummary] = []
    private var _rows: [String] = []
    private var _runEnds = 0
    /// Op counts by kind since the open: the load the app's transcript model must absorb.
    private var _opCounts: [String: Int] = [:]
    private var _failed: String?
    private var _usage: (used: Int64, size: Int64)?
    private var _replay: (loaded: Int64, total: Int64, done: Bool) = (0, 0, false)
    /// GROUSE_REOPEN: every event since `markPhase`, with ms since the mark.
    private var _timeline: [String] = []
    /// GROUSE_TURN: one line per row op since `markPhase`, with the row's id.
    private var _detail: [String] = []
    private var _phaseStart = Date()
    private var _opened = false

    func markPhase() {
        lock.lock(); _timeline = []; _detail = []; _phaseStart = Date(); _opCounts = [:]; _opened = false; lock.unlock()
    }
    var timeline: [String] { lock.lock(); defer { lock.unlock() }; return _timeline }
    var opened: Bool { lock.lock(); defer { lock.unlock() }; return _opened }
    var detail: [String] { lock.lock(); defer { lock.unlock() }; return _detail }
    private func detailNote(_ line: String) {
        lock.lock()
        let ms = Int(Date().timeIntervalSince(_phaseStart) * 1000)
        _detail.append(String(format: "%6d ms  ", ms) + line)
        lock.unlock()
    }
    private func note(_ event: String) {
        lock.lock()
        let ms = Int(Date().timeIntervalSince(_phaseStart) * 1000)
        // Collapse runs of upserts into one line so a 60-row paint reads as one event.
        if event == "upsert", let last = _timeline.last, last.contains(" upsert×") {
            let parts = last.components(separatedBy: " upsert×")
            let n = (Int(parts[1]) ?? 1) + 1
            _timeline[_timeline.count - 1] = "\(parts[0]) upsert×\(n)"
        } else {
            _timeline.append(String(format: "%6d ms  ", ms) + (event == "upsert" ? "upsert×1" : event))
        }
        lock.unlock()
    }

    var status: String { lock.lock(); defer { lock.unlock() }; return _status }
    var sessions: [SessionSummary] { lock.lock(); defer { lock.unlock() }; return _sessions }
    var rows: [String] { lock.lock(); defer { lock.unlock() }; return _rows }
    var runEnds: Int { lock.lock(); defer { lock.unlock() }; return _runEnds }
    var opCounts: [String: Int] { lock.lock(); defer { lock.unlock() }; return _opCounts }
    var failure: String? { lock.lock(); defer { lock.unlock() }; return _failed }
    var usage: (used: Int64, size: Int64)? { lock.lock(); defer { lock.unlock() }; return _usage }
    var replay: (loaded: Int64, total: Int64, done: Bool) {
        lock.lock(); defer { lock.unlock() }; return _replay
    }

    func onStatus(status: ConnectionStatus) {
        let text: String
        switch status {
        case .disconnected: text = "disconnected"
        case .connecting: text = "connecting"
        case .ready: text = "ready"
        case .syncing: text = "syncing"
        case .error(let message): text = "error: \(message)"
        case .alert(let message): text = "alert: \(message)"
        }
        lock.lock(); _status = text; lock.unlock()
        say("  status → \(text)")
    }

    func onSessions(sessions: [SessionSummary]) {
        lock.lock(); _sessions = sessions; lock.unlock()
        say("  sessions → \(sessions.count)")
    }

    func onItem(op: TranscriptOp) {
        // A CLI prints the SHAPE of the stream, not a transcript: this is the proof that
        // the item ops arrive and carry usable rows. The app builds bubbles from the same
        // ops (docs/TRANSCRIPT_MODEL.md).
        let kind: String
        switch op {
        case .upsert: kind = "upsert"
        case .appendText: kind = "appendText"
        case .appendOutput: kind = "appendOutput"
        case .remove: kind = "remove"
        case .window: kind = "window"
        case .reset: kind = "reset"
        }
        lock.lock(); _opCounts[kind, default: 0] += 1; lock.unlock()
        switch op {
        case .window(let oldest, let hasOlder): note("window oldest=\(oldest.isEmpty ? "-" : oldest) hasOlder=\(hasOlder)")
        default: note(kind)
        }
        switch op {
        case .upsert(let item):
            detailNote("upsert seq=\(item.seq) \(item.id.suffix(14)) [\(item.kind)] calls=\(item.calls.count) \(oneLine(item.text, cap: 50))")
        case .remove(let id): detailNote("remove \(id.suffix(14))")
        case .reset(let sid): detailNote("reset \(sid)")
        case .window(let oldest, let hasOlder): detailNote("window oldest=\(oldest.suffix(14)) hasOlder=\(hasOlder)")
        case .appendText, .appendOutput: break
        }
        switch op {
        case .upsert(let item):
            lock.lock()
            _rows.append("[\(item.kind)] \(oneLine(item.text))")
            lock.unlock()
        case .appendText(_, let chunk):
            lock.lock()
            if let last = _rows.indices.last { _rows[last] += chunk }
            lock.unlock()
        case .window(let oldest, let hasOlder):
            say("  window → oldest=\(oldest.isEmpty ? "-" : oldest) hasOlder=\(hasOlder)")
        case .reset:
            lock.lock(); _rows.removeAll(); lock.unlock()
        case .remove, .appendOutput:
            break   // not interesting for a smoke test
        }
    }

    func onUsage(used: Int64, size: Int64, cost: Double, currency: String) {
        lock.lock(); _usage = (used, size); lock.unlock()
    }

    func onActiveRun(sessionId: String, runId: String) {
        note("activeRun \(sessionId) run=\(runId.isEmpty ? "(none)" : String(runId.prefix(8)))")
    }

    func onRunEnded(sessionId: String, stopReason: String) {
        lock.lock(); _runEnds += 1; lock.unlock()
        say("  turn ended (\(stopReason))")
    }

    func onReplayProgress(sessionId: String, loaded: Int64, total: Int64, done: Bool) {
        lock.lock(); _replay = (loaded, total, done); lock.unlock()
        note("replayProgress \(loaded)/\(total) done=\(done)")
    }

    func onSessionOpened(sessionId: String) {
        note("sessionOpened \(sessionId)")
        lock.lock(); _opened = true; lock.unlock()
    }

    func onSessionOpenFailed(sessionId: String, message: String) {
        lock.lock(); _failed = message; lock.unlock()
        say("  OPEN FAILED: \(message)")
    }

    func onPermissionRequest(request: PermissionRequest) {
        // The CLI answers anything it is asked with "cancel": a smoke test must never
        // approve a tool call on the user's behalf.
        say("  permission requested: \(oneLine(request.title)) → cancelling")
        core?.respondPermission(toolCallId: request.toolCallId, outcome: .cancelled)
    }

    /// Set after construction (the listener is needed to build the core).
    var core: Core?
}

func say(_ line: String) {
    FileHandle.standardOutput.write((line + "\n").data(using: .utf8)!)
}

func oneLine(_ text: String, cap: Int = 110) -> String {
    let flat = text.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
    return flat.count <= cap ? flat : String(flat.prefix(cap)) + "…"
}

// MARK: - Env

func env(_ key: String, _ fallback: String = "") -> String {
    ProcessInfo.processInfo.environment[key] ?? fallback
}

let noSend = CommandLine.arguments.contains("--no-send")
let host = env("GROUSE_HOST", "localhost")
let port = UInt16(env("GROUSE_PORT", "3284")) ?? 3284
let key = env("GROUSE_KEY")
let useTls = env("GROUSE_TLS", "1") != "0"
let cwd = env("GROUSE_CWD", NSHomeDirectory())
let cacheDir = env("GROUSE_CACHE",
                   NSHomeDirectory() + "/Library/Caches/grouse-spike")

guard !key.isEmpty else {
    FileHandle.standardError.write("""
    GROUSE_KEY is required (the server's X-Secret-Key).

      GROUSE_HOST=goose.gauvin.id GROUSE_PORT=443 GROUSE_KEY=… ./.build/debug/grouse-spike

    Optional: GROUSE_TLS=0 (plain ws), GROUSE_CWD=/abs/path (session/new needs one that
    exists INSIDE the goose container), GROUSE_CACHE=<dir>, --no-send.
    """.data(using: .utf8)! + Data("\n".utf8))
    exit(2)
}


/// Only `onSessionProbe` matters to the spike: the reopen mode compares the
/// list's freshness fields with the server's own probe.
final class ProbeListener: GrouseUnstableListener, @unchecked Sendable {
    private let lock = NSLock()
    private var probes: [String: (String, Int64)] = [:]
    func probe(_ id: String) -> (String, Int64)? { lock.lock(); defer { lock.unlock() }; return probes[id] }
    func forget(_ id: String) { lock.lock(); probes[id] = nil; lock.unlock() }
    func onExport(data: String) {}
    func onRecipeParams(owner: SessionOwner, requestId: String, parameters: String) {}
    func onElicitation(owner: SessionOwner, requestId: String, schema: String) {}
    func onCompactionStatus(message: String) {}
    func onUsage(used: Int64, size: Int64, cost: Double) {}
    func onMessageUsage(outputTokens: UInt64, elapsedMs: UInt64, timeToFirstTokenMs: UInt64, cost: Double) {}
    func onAppResource(key: String, html: String) {}
    func onRecipes(recipes: String) {}
    func onSchedules(schedules: String) {}
    func onProjects(projects: String) {}
    func onSkills(skills: String) {}
    func onTools(sessionId: String, tools: String) {}
    func onExtensions(extensions: String) {}
    func onSessionExtensions(sessionId: String, extensions: String) {}
    func onExtensionCatalog(sessionId: String, extensions: String) {}
    private var configValues: [String: String] = [:]
    func onConfigValue(key: String, value: String) {
        lock.lock(); configValues[key] = value; lock.unlock()
    }
    func configValue(_ key: String) -> String? {
        lock.lock(); defer { lock.unlock() }
        return configValues[key]
    }
    func onSupportedModels(provider: String, models: String) {}
    func onProviders(providers: String) {}
    func onPeerProviders(peer: String, providers: String) {}
    func onSessionProbe(sessionId: String, updatedAt: String, messageCount: Int64) {
        lock.lock(); probes[sessionId] = (updatedAt, messageCount); lock.unlock()
    }
    private var reports: [String: String] = [:]
    func onContextReport(sessionId: String, report: String) {
        lock.lock(); reports[sessionId] = report; lock.unlock()
    }
    func contextReport(_ sessionId: String) -> String? {
        lock.lock(); defer { lock.unlock() }
        return reports[sessionId]
    }
    func onToolResult(text: String, isError: Bool) {}
    func onDictationConfig(providers: String) {}
    func onTranscript(text: String) {}
    func onError(method: String, message: String) {}
}

// MARK: - Poll a pushed value

@discardableResult
func waitFor(_ what: String, seconds: Double, _ test: () -> Bool) -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
        if test() { return true }
        Thread.sleep(forTimeInterval: 0.1)
    }
    say("TIMEOUT waiting for \(what)")
    return false
}

// MARK: - The run

say("grouse-spike — Mac \u{2192} goose \u{2192} core \u{2192} Swift bindings")
say("server \(useTls ? "wss" : "ws")://\(host):\(port)  cwd=\(cwd)")
say("cache  \(cacheDir)")

let buffer = Buffer()
let core = Core(listener: buffer, cacheDir: cacheDir)
buffer.core = core

let config = ServerConfig(
    host: host,
    port: port,
    secretKey: key,
    useTls: useTls,
    acceptInvalidCerts: false,   // a real cert on the public host; flip for a self-signed one
    caCertPem: nil,
    cwd: cwd,
    autoConnect: false,          // connect() below is the explicit step under test
    clientId: "grouse-cli",      // NOT "grouse-desktop": this must not look like a chat client
    initialRecipeId: nil,
    initialProjectId: nil
)

// GROUSE_PREFETCH=<session id>: what Android does when a finished-turn push arrives —
// resume that one chat on a fresh connection, wait for the stamped save, disconnect.
// No session is created. The caller inspects the cache file before and after.
if let target = ProcessInfo.processInfo.environment["GROUSE_PREFETCH"], !target.isEmpty {
    let began = Date()
    let quiet = env("GROUSE_PREFETCH_QUIET", "1")
    if quiet.contains("f") || quiet == "1" { core.setFeatures(enabled: false) }
    if quiet.contains("a") || quiet == "1" { core.setAssistantStack(enabled: false) }
    if quiet.contains("r") || quiet == "1" { core.setRunSummaries(on: false) }
    if quiet.contains("v") || quiet == "1" { core.setAdvisor(on: false) }
    buffer.markPhase()
    core.connectResume(config: config, sessionId: target)
    let opened = waitFor("the open answer", seconds: 10, { buffer.opened })
    say(String(format: "prefetch: opened=%@ after %.0f ms", String(opened), Date().timeIntervalSince(began) * 1000))
    let settle = Double(env("GROUSE_SETTLE", "2.5")) ?? 2.5
    Thread.sleep(forTimeInterval: settle)
    core.disconnect()
    say(String(format: "prefetch: done after %.0f ms", Date().timeIntervalSince(began) * 1000))
    // A probe still in flight answers after the disconnect: give it time to land, so a
    // save it should NOT make (into the cleared store) would show in the cache file.
    Thread.sleep(forTimeInterval: 3)
    for line in buffer.timeline.filter({ !$0.contains("upsert") }).prefix(40) { say("    \(line)") }
    say(core.turnLog())
    exit(opened ? 0 : 1)
}

say("\n1. connect")
core.connect(config: config)
guard waitFor("the wire to come up", seconds: 30, { buffer.status == "ready" }) else {
    say("FAILED: status is \(buffer.status)")
    exit(1)
}

// GROUSE_TURN=<other id>: run a real turn in GROUSE_SESSION (default: the session this
// connect just created), then switch to <other> and back twice, printing every row op.
// This is the path an idle-chat reopen cannot show: what the cache is stamped with after
// a turn, and whether the next opens merge, repaint or stay quiet.
// GROUSE_DELETE=<session id>: delete a chat a test run created, and nothing else.
if let sid = ProcessInfo.processInfo.environment["GROUSE_DELETE"], !sid.isEmpty {
    core.deleteSession(sessionId: sid)
    Thread.sleep(forTimeInterval: 3)
    say("deleted \(sid)")
    core.disconnect()
    exit(0)
}

// GROUSE_CONTEXT=<session id>: ask the server for that chat's context report and print its
// SHAPE — keys, categories, labels' lengths and token counts — never its text, which
// quotes the conversation.
if let sid = ProcessInfo.processInfo.environment["GROUSE_CONTEXT"], !sid.isEmpty {
    core.openSession(sessionId: sid)
    _ = waitFor("the open answer", seconds: 60, { buffer.opened })
    let reportListener = ProbeListener()
    let unstable = GrouseUnstable(listener: reportListener)
    DispatchQueue.global().async { unstable.contextReport(sessionId: sid) }
    _ = waitFor("the context report", seconds: 30, { reportListener.contextReport(sid) != nil })
    let json = reportListener.contextReport(sid) ?? ""
    say("report: \(json.count) characters")
    func shape(_ value: Any, _ depth: Int) -> String {
        switch value {
        case let dict as [String: Any]:
            let inner = dict.keys.sorted().map { key -> String in
                let v = dict[key]!
                if v is String, !["category", "role", "kind", "type"].contains(key) {
                    return "\(key): <\((v as! String).count) chars>"
                }
                return "\(key): \(shape(v, depth + 1))"
            }
            return "{" + inner.joined(separator: ", ") + "}"
        case let array as [Any]:
            guard let first = array.first else { return "[]" }
            return "[\(array.count) × \(shape(first, depth + 1))]"
        case let string as String:
            return "\"\(string)\""
        default:
            return "\(value)"
        }
    }
    if let data = json.data(using: .utf8), let root = try? JSONSerialization.jsonObject(with: data) {
        say("shape: \(shape(root, 0))")
    }
    core.disconnect()
    exit(0)
}

// GROUSE_CONFIG_READ=<key> with GROUSE_CONFIG_OUT=<file>: read one server config value
// into a file. The value is never printed: it can be a capability URL.
if let key = ProcessInfo.processInfo.environment["GROUSE_CONFIG_READ"], !key.isEmpty {
    let out = env("GROUSE_CONFIG_OUT", "")
    let configListener = ProbeListener()
    let unstable = GrouseUnstable(listener: configListener)
    DispatchQueue.global().async { unstable.configRead(key: key) }
    _ = waitFor("the config value", seconds: 20, { configListener.configValue(key) != nil })
    let value = configListener.configValue(key) ?? ""
    if !out.isEmpty {
        FileManager.default.createFile(atPath: out, contents: Data(value.utf8),
                                       attributes: [.posixPermissions: 0o600])
    }
    say("config \(key): \(value.count) characters\(out.isEmpty ? "" : " written to the file")")
    core.disconnect()
    exit(0)
}

// watch what this one is told for GROUSE_WATCH seconds — is the run announced, do its
// rows stream here, does its end arrive.
if let sid = ProcessInfo.processInfo.environment["GROUSE_ATTACH"], !sid.isEmpty {
    buffer.markPhase()
    core.openSession(sessionId: sid)
    _ = waitFor("the open answer", seconds: 60, { buffer.opened })
    let watch = Double(env("GROUSE_WATCH", "30")) ?? 30
    let step = 5.0
    var waited = 0.0
    while waited < watch {
        Thread.sleep(forTimeInterval: step)
        waited += step
        say(String(format: "  +%.0fs  turnInFlight=%@ rows=%d runEnds=%d", waited,
                   String(core.turnInFlight(sessionId: sid)), buffer.rows.count, buffer.runEnds))
    }
    for line in buffer.timeline { say("    \(line)") }
    say("    -- last rows")
    for row in buffer.rows.suffix(4) { say("      \(oneLine(row))") }
    say("    -- core log")
    say(core.turnLog())
    core.disconnect()
    exit(0)
}

if let other = ProcessInfo.processInfo.environment["GROUSE_TURN"], !other.isEmpty {
    core.listSessions()
    _ = waitFor("sessions", seconds: 30, { !buffer.sessions.isEmpty })
    func dump(_ cap: Int = 40) {
        for line in buffer.timeline { say("    \(line)") }
        let d = buffer.detail
        say("    -- row ops: \(d.count)")
        for line in d.suffix(cap) { say("      \(line)") }
    }
    let wantedTurn = ProcessInfo.processInfo.environment["GROUSE_SESSION"] ?? ""
    let sid = wantedTurn.isEmpty ? (core.activeSessionId() ?? "") : wantedTurn
    say("\nT1. turn session: \(sid)")
    if !wantedTurn.isEmpty {
        buffer.markPhase()
        core.openSession(sessionId: sid)
        _ = waitFor("the open answer", seconds: 60, { buffer.opened })
        _ = waitFor("quiet", seconds: 3, { false })
        dump()
        say("    -- core log after the open")
        say(core.turnLog())
    }
    if ProcessInfo.processInfo.environment["GROUSE_TURN_SKIP_SEND"] == nil {
        say("\nT2. send a prompt")
        buffer.markPhase()
        let text = ProcessInfo.processInfo.environment["GROUSE_PROMPT"]
            ?? "Run the shell command `echo spike-check` once, then reply with exactly: SPIKE-OK"
        core.sendPrompt(prompt: Prompt(blocks: [.text(text: text)]), expect: SendExpect(sessionId: sid))
        let ended = waitFor("the turn to end", seconds: Double(env("GROUSE_TURN_WAIT", "180")) ?? 180, { buffer.runEnds > 0 })
        _ = waitFor("post-turn quiet", seconds: Double(env("GROUSE_POST_WAIT", "6")) ?? 6, { false })
        dump()
        if !ended { say("\nT4. core turn log (turn did not end)"); say(core.turnLog()); exit(1) }
    }
    for round in 1...2 {
        for (label, id) in [("away to \(other)", other), ("back to \(sid)", sid)] {
            say("\nT3.\(round) switch \(label)")
            buffer.markPhase()
            core.openSession(sessionId: id)
            _ = waitFor("the open answer", seconds: 30, { buffer.opened })
            _ = waitFor("a quiet period", seconds: 4, { false })
            dump(id == sid ? 40 : 3)
        }
    }
    say("\nT4. core turn log")
    say(core.turnLog())
    core.disconnect()
    exit(0)
}

say("\n2. list sessions")
core.listSessions()
guard waitFor("sessions", seconds: 30, { !buffer.sessions.isEmpty }) else {
    say("FAILED: no sessions (an empty server?)")
    exit(1)
}
for s in buffer.sessions.prefix(10) {
    let mode = s.mode ?? "-"
    let dev = mode == "dev" ? " </>" : ""
    say("  \(s.id)  [\(mode)]\(dev)  \(oneLine(s.title, cap: 60))  (\(s.messageCount) msgs)")
}

// GROUSE_SESSION picks a chat by id; the default is the newest one.
let wanted = ProcessInfo.processInfo.environment["GROUSE_SESSION"] ?? ""
say("\n3. open \(wanted.isEmpty ? "the newest session" : wanted) and read its transcript")
guard let target = wanted.isEmpty ? buffer.sessions.first
                                  : buffer.sessions.first(where: { $0.id == wanted }) else {
    say("FAILED: no session \(wanted)")
    exit(1)
}
let openedAt = Date()
buffer.markPhase()
core.openSession(sessionId: target.id)
// Either rows arrive (a replay) or the chat is genuinely empty; both are answers.
_ = waitFor("transcript rows or a finished replay", seconds: 60, {
    !buffer.rows.isEmpty || buffer.replay.done
})
// GROUSE_WATCH keeps listening after the first rows, so a background fill or a late paint
// shows up in the op counts.
if let watch = Double(ProcessInfo.processInfo.environment["GROUSE_WATCH"] ?? "") {
    _ = waitFor("the watch period", seconds: watch, { false })
}
say("  rows: \(buffer.rows.count), replay \(buffer.replay.loaded)/\(buffer.replay.total)"
    + String(format: ", %.1fs since open", Date().timeIntervalSince(openedAt)))
say("  ops: " + buffer.opCounts.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }
    .joined(separator: " "))
for row in buffer.rows.suffix(8) { say("    \(oneLine(row))") }
if ProcessInfo.processInfo.environment["GROUSE_REOPEN"] != nil {
    for line in buffer.timeline { say("    \(line)") }
}
if let usage = buffer.usage {
    say("  context: \(usage.used)/\(usage.size) tokens")
}

// GROUSE_REOPEN=<other id>: switch to that chat, then back, and print what the core
// sends for the RETURN — the "click off and back on" path a client should show
// instantly, with no reset and no loading.
if let other = ProcessInfo.processInfo.environment["GROUSE_REOPEN"], !other.isEmpty {
    // Does an open (no prompt) move the server's updatedAt? The cache's freshness test
    // compares against it, so a bump here makes every next open look stale.
    let probeListener = ProbeListener()
    let unstable = GrouseUnstable(listener: probeListener)
    func fields(_ when: String) {
        let row = buffer.sessions.first { $0.id == target.id }
        probeListener.forget(target.id)
        DispatchQueue.global().async { unstable.sessionInfo(sessionId: target.id) }
        _ = waitFor("the probe", seconds: 10, { probeListener.probe(target.id) != nil })
        let probe = probeListener.probe(target.id)
        say("  \(when): list updatedAt=\(row?.updatedAt ?? "?") count=\(row?.messageCount ?? -1)"
            + "   info updatedAt=\(probe?.0 ?? "?") count=\(probe?.1 ?? -1)")
    }
    fields("after open ")
    core.listSessions()
    _ = waitFor("a fresh list", seconds: 4, { false })
    fields("after relist")
    for (label, id) in [("away to \(other)", other), ("back to \(target.id)", target.id)] {
        say("\n3b. switch \(label)")
        buffer.markPhase()
        core.openSession(sessionId: id)
        _ = waitFor("the open answer", seconds: 30, { buffer.opened })
        _ = waitFor("a quiet period", seconds: 4, { false })
        for line in buffer.timeline { say("    \(line)") }
    }
}

if noSend {
    say("\n4. skipped (--no-send)")
} else {
    say("\n4. send a prompt and wait for the turn to end")
    core.sendPrompt(
        prompt: Prompt(blocks: [.text(text: "Reply with exactly: SPIKE-OK")]),
        expect: SendExpect(sessionId: target.id)
    )
    let ended = waitFor("the turn to end", seconds: Double(env("GROUSE_TURN_WAIT", "180")) ?? 180, { buffer.runEnds > 0 })
    say("  last rows:")
    for row in buffer.rows.suffix(4) { say("    \(oneLine(row))") }
    if !ended { exit(1) }
}

say("\nOK — bindings, transport, transcript and (if run) a prompt all work from Swift.")
core.disconnect()
