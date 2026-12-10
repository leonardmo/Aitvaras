/// The app's copy of a transcript window: like `ActivityWindow`, plus rows
/// that change in place and the chat's live state. Pure data, so the
/// follow and anchor logic built on it is testable without a view.
public struct TranscriptWindow: Equatable, Sendable {
    public private(set) var rows: [TranscriptRow] = []
    /// Rows in the whole chat.
    public private(set) var total: UInt64 = 0
    /// Rows after the window's last row.
    public private(set) var newer: UInt64 = 0
    public private(set) var live = TranscriptLive(state: .seen)
    /// Text streaming in after the last row (chat.md, "Streaming answers").
    public private(set) var stream: Streaming?

    public init() {}

    /// What a batch did, in terms a table view can apply without reloading:
    /// removals first (front, back), then insertions (front, back), then
    /// the rows that changed in place (indexes after the batch).
    public struct Change: Equatable, Sendable {
        public var reset = false
        public var removedFront = 0
        public var removedBack = 0
        public var prepended = 0
        public var appended = 0
        public var updated: Set<UInt64> = []
        public var liveChanged = false
        /// The streaming text changed in any way.
        public var streamChanged = false
        /// It started over: every block may differ.
        public var streamStarted = false
        /// It ended (its row arrives in the same or a later batch).
        public var streamEnded = false

        public init() {}

        public var touchesRows: Bool {
            reset || removedFront > 0 || removedBack > 0 || prepended > 0 || appended > 0
        }
    }

    /// Applies a batch and says what changed. A batch with a reset is
    /// reported as a reset (the table reloads).
    @discardableResult
    public mutating func apply(_ patches: [TranscriptPatch]) -> Change {
        var change = Change()
        for patch in patches {
            switch patch {
            case .reset(let all, let total, let newer, let live, let streaming):
                rows = all
                self.total = total
                self.newer = newer
                self.live = live
                stream = streaming
                change = Change()
                change.reset = true
            case .append(let added):
                rows.append(contentsOf: added)
                change.appended += added.count
            case .prepend(let added):
                rows.insert(contentsOf: added, at: 0)
                change.prepended += added.count
            case .trimFront(let count):
                let count = min(Int(count), rows.count)
                rows.removeFirst(count)
                let cancelled = min(count, change.prepended)
                change.prepended -= cancelled
                change.removedFront += count - cancelled
            case .trimBack(let count):
                let count = min(Int(count), rows.count)
                rows.removeLast(count)
                let cancelled = min(count, change.appended)
                change.appended -= cancelled
                change.removedBack += count - cancelled
            case .update(let changed):
                for row in changed {
                    // Not in the window: a core bug; the next reset repairs it.
                    guard let index = index(of: row.seq) else { continue }
                    rows[index] = row
                    change.updated.insert(row.seq)
                }
            case .counts(let total, let newer):
                self.total = total
                self.newer = newer
            case .live(let live):
                if live != self.live {
                    self.live = live
                    change.liveChanged = true
                }
            case .stream(let streamChange):
                change.streamChanged = true
                switch streamChange {
                case .start(let streaming):
                    stream = streaming
                    change.streamStarted = true
                case .grow(let committed, let tail):
                    // A grow without a start is a core bug; the next reset
                    // repairs it.
                    stream?.committed.append(contentsOf: committed)
                    stream?.tail = tail
                case .end:
                    stream = nil
                    change.streamEnded = true
                }
            }
        }
        if change.reset {
            var reset = Change()
            reset.reset = true
            return reset
        }
        return change
    }

    /// The row index of a row, if it's in the window. Rows are contiguous
    /// by `seq`, so this is arithmetic.
    public func index(of seq: UInt64) -> Int? {
        guard let first = rows.first?.seq, seq >= first else { return nil }
        let index = Int(seq - first)
        return index < rows.count ? index : nil
    }

    /// Whether the window ends at the chat's newest row.
    public var reachesEnd: Bool { newer == 0 }

    /// The streaming text to show after the last row: only while the
    /// window reaches the end.
    public var streaming: Streaming? { reachesEnd ? stream : nil }
}
