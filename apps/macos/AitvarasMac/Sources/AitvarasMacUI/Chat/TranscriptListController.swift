import AitvarasCore
import AppKit
import Observation

/// What the chat pane shows around the transcript: "Jump to latest" and
/// the chat's state.
@MainActor
@Observable
public final class TranscriptFollowState {
    public internal(set) var isFollowing = true
    public internal(set) var newer: UInt64 = 0
    public internal(set) var total: UInt64 = 0
    public internal(set) var live = TranscriptLive(state: .seen, streaming: nil)
    /// False until the first batch.
    public internal(set) var hasLoaded = false
}

/// One chat's transcript: a windowed list whose rows have different heights
/// and can change in place.
///
/// The scroll rule is the activity list's (docs/features/chat.md,
/// "Following"): at the bottom the newest content is always fully visible,
/// including a row that grows (tool output, streaming text); scrolled
/// anywhere else, nothing on screen moves, whatever grows, shrinks, arrives
/// or leaves above or below. Only the user leaves or rejoins the bottom.
///
/// Heights are measured once per row and table width, and kept until the
/// row changes or the width does. A resize re-measures only the rows in the
/// window (at most a few hundred), never the whole chat.
@MainActor
public final class TranscriptListController: NSObject {
    /// Rows kept while following.
    public static let tailRows: UInt32 = 150
    /// Rows kept on each side of the viewport while scrolled back.
    static let span: UInt32 = 300
    /// How close (in rows) the viewport may get to the window's edge before
    /// the window moves.
    static let edgeRows = 40

    public let scrollView: NSScrollView
    let tableView: NSTableView
    public let state = TranscriptFollowState()
    public private(set) var window = TranscriptWindow()
    var actions = TranscriptActions()

    private let request: (WindowRequest) -> Void
    private var lastRequest: WindowRequest
    private var adjusting = 0
    private var lastViewportSize: NSSize = .zero
    /// Heights at `measuredWidth`, by row `seq`.
    private var heights: [UInt64: CGFloat] = [:]
    private var streamingHeight: CGFloat?
    private var measuredWidth: CGFloat = 0
    /// Row measurements so far (cache misses), for the resize budget.
    private(set) var measurements = 0
    /// Answers being typed in question cards, by row.
    private var inputs: [UInt64: QuestionInputs] = [:]

    public init(request: @escaping (WindowRequest) -> Void) {
        self.request = request
        lastRequest = .tail(rows: Self.tailRows)

        let table = TranscriptTableView()
        table.headerView = nil
        table.usesAutomaticRowHeights = false
        table.intercellSpacing = .zero
        table.style = .plain
        table.backgroundColor = .clear
        table.selectionHighlightStyle = .none
        table.allowsEmptySelection = true
        table.focusRingType = .none
        let column = NSTableColumn(identifier: .init("row"))
        column.resizingMask = .autoresizingMask
        table.addTableColumn(column)
        table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        tableView = table

        let scroll = NSScrollView()
        scroll.documentView = table
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = false
        scroll.autohidesScrollers = true
        // A scroller appearing must not narrow the rows (and re-measure them).
        scroll.scrollerStyle = .overlay
        scroll.drawsBackground = false
        scroll.automaticallyAdjustsContentInsets = false
        scroll.contentInsets = .init()
        scroll.contentView.postsBoundsChangedNotifications = true
        scroll.contentView.postsFrameChangedNotifications = true
        scrollView = scroll

        super.init()
        table.dataSource = self
        table.delegate = self
        table.onUserKey = { [weak self] in self?.userScrolled() }
        NotificationCenter.default.addObserver(
            self, selector: #selector(boundsChanged),
            name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(resized),
            name: NSView.frameDidChangeNotification, object: scroll.contentView)
    }

    // MARK: Patches

    /// Rows the table shows: the window, plus streaming text at the end.
    var tableRowCount: Int { window.rows.count + (window.streaming == nil ? 0 : 1) }

    /// Applies one batch from the core.
    public func apply(_ patches: [TranscriptPatch]) {
        let anchor = state.isFollowing ? nil : captureAnchor()
        let before = window.rows.count
        let hadStreaming = window.streaming != nil
        let change = window.apply(patches)
        state.newer = window.newer
        state.total = window.total
        state.live = window.live
        state.hasLoaded = true

        if change.reset {
            heights.removeAll()
            inputs.removeAll()
        }
        // Rows coming back into the window may have changed while they were
        // out of it (the core sends them as new rows, not as updates).
        // Typed answers stay.
        for seq in window.rows.prefix(change.prepended).map(\.seq)
            + window.rows.suffix(change.appended).map(\.seq) {
            heights[seq] = nil
        }
        for seq in change.updated {
            heights[seq] = nil
            inputs[seq] = nil
        }
        streamingHeight = nil
        if heights.count > 3 * max(window.rows.count, 50) {
            let first = window.rows.first?.seq ?? 0
            let last = window.rows.last?.seq ?? 0
            heights = heights.filter { $0.key >= first && $0.key <= last }
        }

        adjust {
            if change.reset {
                tableView.reloadData()
            } else {
                tableView.beginUpdates()
                if hadStreaming {
                    tableView.removeRows(at: [before], withAnimation: [])
                }
                if change.removedFront > 0 {
                    tableView.removeRows(at: IndexSet(0..<change.removedFront), withAnimation: [])
                }
                let kept = before - change.removedFront
                if change.removedBack > 0 {
                    tableView.removeRows(
                        at: IndexSet((kept - change.removedBack)..<kept), withAnimation: [])
                }
                if change.prepended > 0 {
                    tableView.insertRows(at: IndexSet(0..<change.prepended), withAnimation: [])
                }
                if change.appended > 0 {
                    let count = window.rows.count
                    tableView.insertRows(
                        at: IndexSet((count - change.appended)..<count), withAnimation: [])
                }
                if window.streaming != nil {
                    tableView.insertRows(at: [window.rows.count], withAnimation: [])
                }
                tableView.endUpdates()
                let changed = IndexSet(change.updated.compactMap { window.index(of: $0) })
                if !changed.isEmpty {
                    tableView.noteHeightOfRows(withIndexesChanged: changed)
                    tableView.reloadData(forRowIndexes: changed, columnIndexes: [0])
                }
            }
            tableView.tile()
            if state.isFollowing {
                scrollToBottom()
            } else if let anchor, let index = window.index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
        if !state.isFollowing {
            loadMoreIfNearEdge()
        }
    }

    // MARK: Heights

    private var width: CGFloat { max(1, scrollView.contentView.bounds.width) }

    func layout(ofRow row: Int) -> RowLayout {
        if row < window.rows.count {
            let entry = window.rows[row]
            return TranscriptLayouts.layout(entry.item, actions: actions, inputs: inputs(for: entry.seq))
        }
        return TranscriptLayouts.streaming(window.streaming ?? Markdown(text: "", blocks: []))
    }

    private func inputs(for seq: UInt64) -> QuestionInputs {
        if let existing = inputs[seq] { return existing }
        let created = QuestionInputs()
        inputs[seq] = created
        return created
    }

    func height(ofRow row: Int) -> CGFloat {
        if width != measuredWidth {
            heights.removeAll()
            streamingHeight = nil
            measuredWidth = width
        }
        if row >= window.rows.count {
            if let streamingHeight { return streamingHeight }
            measurements += 1
            let height = layout(ofRow: row).height(width: width)
            streamingHeight = height
            return height
        }
        let seq = window.rows[row].seq
        if let height = heights[seq] { return height }
        measurements += 1
        let height = layout(ofRow: row).height(width: width)
        heights[seq] = height
        return height
    }

    // MARK: User actions

    /// "Jump to latest": follow the end again.
    public func jumpToLatest() {
        state.isFollowing = true
        send(.tail(rows: Self.tailRows))
        adjust { scrollToBottom() }
    }

    // MARK: Scrolling

    /// The viewport changed size. Never the user leaving the bottom.
    @objc private func resized(_ note: Notification) {
        let size = scrollView.contentView.bounds.size
        let widthChanged = size.width != lastViewportSize.width
        // Heights are still those of the old width here.
        let anchor = state.isFollowing ? nil : captureAnchor()
        lastViewportSize = size
        adjust {
            if widthChanged, tableRowCount > 0 {
                tableView.noteHeightOfRows(withIndexesChanged: IndexSet(0..<tableRowCount))
            }
            if state.isFollowing {
                scrollToBottom()
            } else if let anchor, let index = window.index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
    }

    @objc private func boundsChanged(_ note: Notification) {
        if scrollView.contentView.bounds.size != lastViewportSize {
            resized(note)
            return
        }
        if adjusting == 0 {
            userScrolled()
        }
    }

    /// The user moved the list: follow if they're at the very end,
    /// otherwise hold still and keep rows loaded around the viewport.
    func userScrolled() {
        let follow = isAtBottom && window.reachesEnd
        if follow != state.isFollowing {
            state.isFollowing = follow
            if follow {
                send(.tail(rows: Self.tailRows))
            } else if let seq = firstVisibleSeq {
                send(.around(seq: seq, before: Self.span, after: Self.span))
            }
        }
        if !follow {
            loadMoreIfNearEdge()
        }
    }

    private func loadMoreIfNearEdge() {
        let visible = tableView.rows(in: scrollView.contentView.bounds)
        guard visible.length > 0, !window.rows.isEmpty else { return }
        let firstSeq = window.rows[0].seq
        let nearTop = visible.location < Self.edgeRows && firstSeq > 1
        let nearBottom = visible.location + visible.length > window.rows.count - Self.edgeRows
            && !window.reachesEnd
        guard nearTop || nearBottom else { return }
        let middle = min(visible.location + visible.length / 2, window.rows.count - 1)
        let center = window.rows[middle].seq
        if case .around(let seq, _, _) = lastRequest,
           seq.distance(to: center).magnitude < UInt64(Self.edgeRows) {
            return
        }
        send(.around(seq: center, before: Self.span, after: Self.span))
    }

    private func send(_ window: WindowRequest) {
        guard window != lastRequest else { return }
        lastRequest = window
        request(window)
    }

    var isAtBottom: Bool {
        scrollView.contentView.bounds.maxY >= tableView.frame.height - 1
    }

    private var firstVisibleSeq: UInt64? {
        let row = tableView.row(at: NSPoint(x: 0, y: scrollView.contentView.bounds.minY))
        return row >= 0 && row < window.rows.count ? window.rows[row].seq : nil
    }

    private struct Anchor {
        let seq: UInt64
        /// From the row's top to the viewport's top.
        let offset: CGFloat
    }

    private func captureAnchor() -> Anchor? {
        let top = scrollView.contentView.bounds.minY
        let row = tableView.row(at: NSPoint(x: 0, y: top))
        guard row >= 0, row < window.rows.count else { return nil }
        return Anchor(seq: window.rows[row].seq, offset: top - tableView.rect(ofRow: row).minY)
    }

    private func scrollToBottom() {
        setTop(tableView.frame.height - scrollView.contentView.bounds.height)
    }

    private func setTop(_ y: CGFloat) {
        let maxTop = max(0, tableView.frame.height - scrollView.contentView.bounds.height)
        let top = min(max(0, y), maxTop)
        let clip = scrollView.contentView
        guard clip.bounds.minY != top else { return }
        clip.scroll(to: NSPoint(x: clip.bounds.minX, y: top))
        scrollView.reflectScrolledClipView(clip)
    }

    private func adjust(_ body: () -> Void) {
        adjusting += 1
        body()
        adjusting -= 1
    }
}

extension TranscriptListController: NSTableViewDataSource, NSTableViewDelegate {
    public func numberOfRows(in tableView: NSTableView) -> Int {
        tableRowCount
    }

    public func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        height(ofRow: row)
    }

    public func tableView(
        _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
    ) -> NSView? {
        let view = tableView.makeView(withIdentifier: TranscriptRowView.identifier, owner: nil)
            as? TranscriptRowView ?? TranscriptRowView()
        let seq = row < window.rows.count ? window.rows[row].seq : nil
        view.show(layout(ofRow: row), inputs: seq.map { inputs(for: $0) } ?? QuestionInputs())
        return view
    }
}

/// Reports keyboard scrolling as the user's.
final class TranscriptTableView: NSTableView {
    var onUserKey: (() -> Void)?

    override func keyDown(with event: NSEvent) {
        super.keyDown(with: event)
        onUserKey?()
    }
}
