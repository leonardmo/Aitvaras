/// The app's copy of a windowed list: the rows of the current window and
/// the log's size. Pure data, so the follow and anchor logic built on it is
/// testable without a view.
public struct ActivityWindow: Equatable, Sendable {
    public private(set) var rows: [ActivityRow] = []
    /// Entries in the whole log.
    public private(set) var total: UInt64 = 0
    /// Entries after the window's last row ("N new").
    public private(set) var newer: UInt64 = 0

    public init() {}

    /// What a batch did, in terms a table view can apply without reloading:
    /// removals first (front, back), then insertions (front, back).
    public struct Change: Equatable, Sendable {
        public var reset = false
        public var removedFront = 0
        public var removedBack = 0
        public var prepended = 0
        public var appended = 0

        public init(
            reset: Bool = false, removedFront: Int = 0, removedBack: Int = 0,
            prepended: Int = 0, appended: Int = 0
        ) {
            self.reset = reset
            self.removedFront = removedFront
            self.removedBack = removedBack
            self.prepended = prepended
            self.appended = appended
        }

        public var touchesRows: Bool {
            reset || removedFront > 0 || removedBack > 0 || prepended > 0 || appended > 0
        }
    }

    /// Applies a batch and says what changed. A batch with a reset is
    /// reported as a reset only (the table reloads).
    @discardableResult
    public mutating func apply(_ patches: [ActivityPatch]) -> Change {
        var change = Change()
        for patch in patches {
            switch patch {
            case .reset(let all, let total, let newer):
                rows = all
                self.total = total
                self.newer = newer
                change = Change(reset: true)
            case .append(let added):
                rows.append(contentsOf: added)
                change.appended += added.count
            case .prepend(let added):
                rows.insert(contentsOf: added, at: 0)
                change.prepended += added.count
            case .trimFront(let count):
                let count = min(Int(count), rows.count)
                rows.removeFirst(count)
                // Rows prepended earlier in the same batch and trimmed again
                // never reached the table.
                let cancelled = min(count, change.prepended)
                change.prepended -= cancelled
                change.removedFront += count - cancelled
            case .trimBack(let count):
                let count = min(Int(count), rows.count)
                rows.removeLast(count)
                let cancelled = min(count, change.appended)
                change.appended -= cancelled
                change.removedBack += count - cancelled
            case .counts(let total, let newer):
                self.total = total
                self.newer = newer
            }
        }
        if change.reset {
            return Change(reset: true)
        }
        return change
    }

    /// The row index of an entry, if it's in the window. Rows are
    /// contiguous by `seq`, so this is arithmetic, not a search.
    public func index(of seq: UInt64) -> Int? {
        guard let first = rows.first?.seq, seq >= first else { return nil }
        let index = Int(seq - first)
        return index < rows.count ? index : nil
    }

    /// Whether the window ends at the log's newest entry.
    public var reachesEnd: Bool { newer == 0 }
}
