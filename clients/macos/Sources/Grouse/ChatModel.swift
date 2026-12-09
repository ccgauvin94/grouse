import AppKit
import Foundation
import SwiftUI
import GrouseCore

/// One transcript row. A class, not a struct, so a streamed chunk republishes THIS row only:
/// the list's array changes only when a row is inserted or removed, never per token.
///
/// `id` is the CORE's item id and the view's identity. `item` is the full record, so a view
/// can draw any field (calls, steps, images, files, summary…) without this model growing a
/// mirror of each one.
final class RowModel: ObservableObject, Identifiable {
    let id: String
    @Published private(set) var item: Item
    /// True from the first `AppendText` until the core's authoritative `Upsert` (or the
    /// turn's end). A streaming row is drawn as plain text: re-parsing Markdown per token is
    /// the quadratic trap AGENTS.md forbids.
    @Published private(set) var streaming = false
    /// Per-row disclosure state (tool/thought/group rows). Lives here so it survives the
    /// row being scrolled out of a lazy stack and back.
    @Published var expanded = false

    var seq: UInt32 { item.seq }

    init(item: Item) {
        self.id = item.id
        self.item = item
    }

    func replace(with item: Item) {
        self.item = item
        if streaming { streaming = false }
    }

    func appendText(_ chunk: String) {
        item.text += chunk
        if !streaming { streaming = true }
    }

    /// KDE keeps the FULL output and truncates only the display, so "Copy output" copies
    /// everything. Same here.
    func appendOutput(_ chunk: String) {
        item.output += chunk
    }

    func endStreaming() {
        if streaming { streaming = false }
    }

    // MARK: Render caches (not published: they derive from `item`, which is)

    private var markdownCache: (text: String, blocks: [MarkdownBlock])?
    private var imageCache: (sources: [String], images: [NSImage])?

    /// Parsed once per finished text, not per redraw.
    func markdownBlocks() -> [MarkdownBlock] {
        if let cache = markdownCache, cache.text == item.text { return cache.blocks }
        let blocks = MarkdownParser.parse(item.text)
        markdownCache = (item.text, blocks)
        return blocks
    }

    /// `Item.images` are `data:<mime>;base64,…` URIs; the bytes travel in the item, so there
    /// is no core call. Decoded once per row.
    func decodedImages() -> [NSImage] {
        if let cache = imageCache, cache.sources == item.images { return cache.images }
        let images = item.images.compactMap(decodeDataURI)
        imageCache = (item.images, images)
        return images
    }
}

private func decodeDataURI(_ uri: String) -> NSImage? {
    guard uri.hasPrefix("data:"), let comma = uri.firstIndex(of: ",") else { return nil }
    let header = uri[uri.startIndex..<comma]
    guard header.hasSuffix(";base64"),
          let data = Data(base64Encoded: String(uri[uri.index(after: comma)...]),
                          options: .ignoreUnknownCharacters) else { return nil }
    return NSImage(data: data)
}

/// The transcript the chat view draws, built from the core's `TranscriptOp`s
/// (docs/TRANSCRIPT_MODEL.md). Rules, each of which another client learned the hard way:
///
/// * **Order is `Item.seq`, never arrival.** A row is inserted before the first row with a
///   greater seq; an existing id is replaced in place.
/// * **A paint lands once.** `Reset` opens a buffer; the Upserts collect in it; `Window`
///   lands it as ONE array assignment (or a timeout does, if the Window never comes). The
///   old rows stay on screen until then, and `RowModel`s are reused by id so SwiftUI keeps
///   their identity.
/// * **A load-older page lands once.** Upserts whose seq is below the floor captured when
///   the page was requested, for ids we do not hold, are buffered and prepended on the
///   `Window` that answers the request. Anything else is live and lands in place.
/// * **`Window` is a cursor, not a trim.** It carries `hasOlder`; it never removes rows.
final class ChatModel: ObservableObject {
    @Published private(set) var rows: [RowModel] = []
    /// `window.has_older` from the last Window op — history the core can still page in.
    @Published private(set) var hasOlder = false
    /// Bumps each time a paint lands. The view pins to the end on it (an open lands at the
    /// bottom; there is no read marker).
    @Published private(set) var paintCount = 0
    /// Set when a load-older page landed: the id that was on top BEFORE the prepend, so the
    /// view can keep the reader's place anchored on an id, never an index.
    @Published private(set) var prependAnchorId: String?
    /// True while a load-older request is outstanding.
    @Published private(set) var loadingOlder = false

    private var byId: [String: RowModel] = [:]

    // Paint buffer: non-nil between Reset and the Window that ends the paint.
    private var paintBuffer: [String: Item]?
    private var paintGeneration = 0
    private static let paintTimeout: TimeInterval = 3

    // Load-older page: the floor is the seq of the oldest row held when the page was asked for.
    private var olderFloor: UInt32?
    private var olderBuffer: [String: Item] = [:]

    // MARK: - Snapshot (a failed open puts the previous chat back)

    struct Snapshot {
        let rows: [RowModel]
        let hasOlder: Bool
    }

    func snapshot() -> Snapshot {
        Snapshot(rows: rows, hasOlder: hasOlder)
    }

    func restore(_ snapshot: Snapshot) {
        cancelBuffers()
        setRows(snapshot.rows)
        hasOlder = snapshot.hasOlder
        paintCount += 1
    }

    func row(id: String) -> RowModel? {
        byId[id]
    }

    var newestRow: RowModel? { rows.last }

    func reset() {
        cancelBuffers()
        setRows([])
        hasOlder = false
        prependAnchorId = nil
    }

    // MARK: - Load older

    /// Call BEFORE `core.loadOlder`. Returns false when there is nothing to page from (or a
    /// page is already outstanding), in which case the caller must not ask the core.
    func beginLoadOlder() -> Bool {
        guard !loadingOlder, paintBuffer == nil, hasOlder, let oldest = rows.first else {
            return false
        }
        olderFloor = oldest.seq
        olderBuffer = [:]
        loadingOlder = true
        NSLog("grouse.transcript: load_older floor=%u rows=%d", oldest.seq, rows.count)
        return true
    }

    // MARK: - Ops

    func apply(_ op: TranscriptOp) {
        switch op {
        case .reset:
            beginPaint()

        case .upsert(let item):
            upsert(item)

        case .appendText(let id, let chunk):
            if paintBuffer?[id] != nil {
                paintBuffer?[id]?.text += chunk
            } else if olderBuffer[id] != nil {
                olderBuffer[id]?.text += chunk
            } else {
                byId[id]?.appendText(chunk)
            }

        case .appendOutput(let id, let chunk):
            if paintBuffer?[id] != nil {
                paintBuffer?[id]?.output += chunk
            } else if olderBuffer[id] != nil {
                olderBuffer[id]?.output += chunk
            } else {
                byId[id]?.appendOutput(chunk)
            }

        case .remove(let id):
            paintBuffer?[id] = nil
            olderBuffer[id] = nil
            if let idx = rows.firstIndex(where: { $0.id == id }) {
                rows.remove(at: idx)
                byId[id] = nil
            }

        case .window(_, let hasOlder):
            self.hasOlder = hasOlder
            if paintBuffer != nil {
                landPaint(reason: "window")
            } else if olderFloor != nil {
                landOlderPage()
            }
        }
    }

    /// The turn is over: no row is still being written.
    func endTurn() {
        for row in rows where row.streaming { row.endStreaming() }
    }

    // MARK: - Internals

    private func upsert(_ item: Item) {
        if paintBuffer != nil {
            paintBuffer?[item.id] = item
            return
        }
        if let floor = olderFloor, item.seq < floor, byId[item.id] == nil {
            olderBuffer[item.id] = item
            return
        }
        if let existing = byId[item.id] {
            let moved = existing.seq != item.seq
            existing.replace(with: item)
            if moved {
                // Rare (a merge re-stamped the row): put it back in seq order.
                rows.removeAll { $0.id == item.id }
                insertBySeq(existing)
            }
            return
        }
        let row = RowModel(item: item)
        byId[item.id] = row
        insertBySeq(row)
    }

    private func insertBySeq(_ row: RowModel) {
        // Fast path: the common case is a new newest row.
        if let last = rows.last, last.seq <= row.seq {
            rows.append(row)
            return
        }
        let idx = rows.firstIndex { $0.seq > row.seq } ?? rows.endIndex
        rows.insert(row, at: idx)
    }

    private func beginPaint() {
        // A paint supersedes any outstanding page: its rows will be re-sent if still wanted.
        olderFloor = nil
        olderBuffer = [:]
        loadingOlder = false
        paintBuffer = [:]
        paintGeneration += 1
        let generation = paintGeneration
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.paintTimeout) { [weak self] in
            guard let self, self.paintGeneration == generation, self.paintBuffer != nil else { return }
            self.landPaint(reason: "timeout")
        }
    }

    private func landPaint(reason: String) {
        guard let buffer = paintBuffer else { return }
        paintBuffer = nil
        let items = buffer.values.sorted { $0.seq < $1.seq }
        var next: [RowModel] = []
        next.reserveCapacity(items.count)
        for item in items {
            if let existing = byId[item.id] {
                existing.replace(with: item)
                next.append(existing)
            } else {
                next.append(RowModel(item: item))
            }
        }
        setRows(next)
        prependAnchorId = nil
        paintCount += 1
        NSLog("grouse.transcript: paint landed rows=%d reason=%@ hasOlder=%d",
              next.count, reason, hasOlder ? 1 : 0)
    }

    private func landOlderPage() {
        let anchor = rows.first?.id
        let page = olderBuffer.values.sorted { $0.seq < $1.seq }.map { RowModel(item: $0) }
        olderFloor = nil
        olderBuffer = [:]
        loadingOlder = false
        guard !page.isEmpty else {
            NSLog("grouse.transcript: load_older page empty hasOlder=%d", hasOlder ? 1 : 0)
            return
        }
        for row in page { byId[row.id] = row }
        rows = page + rows
        prependAnchorId = anchor
        NSLog("grouse.transcript: load_older landed page=%d rows=%d", page.count, rows.count)
    }

    private func cancelBuffers() {
        paintBuffer = nil
        paintGeneration += 1
        olderFloor = nil
        olderBuffer = [:]
        loadingOlder = false
    }

    private func setRows(_ next: [RowModel]) {
        rows = next
        byId = Dictionary(next.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
    }
}

extension ItemKind {
    /// Stable string names for logging and for views that switch on a kind.
    var name: String {
        switch self {
        case .user: return "user"
        case .agent: return "agent"
        case .thought: return "thought"
        case .tool: return "tool"
        case .toolGroup: return "toolGroup"
        case .chart: return "chart"
        case .mcpApp: return "mcpApp"
        case .file: return "file"
        case .error: return "error"
        case .advisor: return "advisor"
        }
    }
}
