import AitvarasCore
import AppKit
import Observation

/// What the activity screen's overlay shows ("Jump to latest (N new)").
@MainActor
@Observable
public final class ActivityFollowState {
    public internal(set) var isFollowing = true
    public internal(set) var newer: UInt64 = 0
    public internal(set) var total: UInt64 = 0
}

/// The activity list: a windowed list of fixed-height rows.
///
/// The scroll rule (docs/features/chat.md, "Following"):
/// - At the bottom, the list follows: after every update and every resize
///   the newest row is fully visible.
/// - Scrolled anywhere else, nothing moves: after every update the first
///   visible row sits at exactly the same pixel, whatever was added or
///   removed above or below it.
///
/// Only the user leaves or rejoins the bottom. Every scroll the controller
/// doesn't make itself (trackpad, wheel, scroller, keyboard) counts as the
/// user's; resizes and the controller's own scrolls don't.
///
/// Rows have one fixed height, so a resize never measures anything and
/// positions are arithmetic.
@MainActor
public final class ActivityListController: NSObject {
    public static let rowHeight: CGFloat = 44
    /// Rows kept while following.
    public static let tailRows: UInt32 = 200
    /// Rows kept on each side of the viewport while scrolled back.
    static let span: UInt32 = 600
    /// How close (in rows) the viewport may get to the window's edge before
    /// the window moves.
    static let edgeRows = 100

    public let scrollView: NSScrollView
    let tableView: NSTableView
    public let state = ActivityFollowState()
    public private(set) var window = ActivityWindow()

    private let request: (WindowRequest) -> Void
    /// What explains an entry's command; nil where nothing does.
    var explain: @MainActor (ActivityRow) -> AskExplanation? = { _ in nil }
    private var lastRequest: WindowRequest
    /// Inside the controller's own scroll or table update.
    private var adjusting = 0
    private var lastViewportSize: NSSize = .zero
    /// An entry to reveal once it arrives (a search hit).
    private var pendingReveal: UInt64?
    /// Highlighted after a reveal.
    public private(set) var highlighted: UInt64?

    /// `request` moves the core's window; the core answers with patches.
    public init(request: @escaping (WindowRequest) -> Void) {
        self.request = request
        lastRequest = .tail(rows: Self.tailRows)

        let table = ActivityTableView()
        table.headerView = nil
        table.rowHeight = Self.rowHeight
        table.usesAutomaticRowHeights = false
        table.intercellSpacing = .zero
        table.style = .plain
        table.backgroundColor = .clear
        table.selectionHighlightStyle = .none
        table.allowsEmptySelection = true
        table.focusRingType = .none
        let column = NSTableColumn(identifier: .init("entry"))
        column.resizingMask = .autoresizingMask
        table.addTableColumn(column)
        table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        tableView = table

        let scroll = NSScrollView()
        scroll.documentView = table
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = false
        scroll.autohidesScrollers = true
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
            name: NSView.boundsDidChangeNotification, object: scroll.contentView
        )
        NotificationCenter.default.addObserver(
            self, selector: #selector(resized),
            name: NSView.frameDidChangeNotification, object: scroll.contentView
        )
    }

    // MARK: Patches

    /// Applies one batch from the core.
    public func apply(_ patches: [ActivityPatch]) {
        let anchor = state.isFollowing ? nil : captureAnchor()
        let before = window.rows.count
        let change = window.apply(patches)
        state.newer = window.newer
        state.total = window.total

        adjust {
            if change.reset {
                tableView.reloadData()
            } else if change.touchesRows {
                tableView.beginUpdates()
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
                tableView.endUpdates()
            }
            tableView.tile()

            if state.isFollowing {
                scrollToBottom()
            } else if let seq = pendingReveal, let index = window.index(of: seq) {
                pendingReveal = nil
                center(index)
            } else if let anchor, let index = window.index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
        if !state.isFollowing {
            loadMoreIfNearEdge()
        }
    }

    // MARK: User actions

    /// "Jump to latest": follow the end again.
    public func jumpToLatest() {
        pendingReveal = nil
        highlighted = nil
        state.isFollowing = true
        send(.tail(rows: Self.tailRows))
        adjust { scrollToBottom() }
        refreshVisibleRows() // drops the highlight
    }

    /// Redraws only the rows on screen.
    private func refreshVisibleRows() {
        let range = tableView.rows(in: scrollView.contentView.bounds)
        guard range.length > 0 else { return }
        tableView.reloadData(
            forRowIndexes: IndexSet(integersIn: range.location..<(range.location + range.length)),
            columnIndexes: [0])
    }

    /// Shows one entry (a search hit), loading its part of the log first
    /// when needed.
    public func reveal(_ seq: UInt64) {
        state.isFollowing = false
        highlighted = seq
        if let index = window.index(of: seq) {
            adjust { center(index) }
            refreshVisibleRows()
            loadMoreIfNearEdge()
        } else {
            pendingReveal = seq
            send(.around(seq: seq, before: Self.span / 2, after: Self.span / 2))
        }
    }

    // MARK: Scrolling

    /// The viewport changed size (a window resize, a card above appearing).
    /// That is never the user leaving the bottom.
    @objc private func resized(_ note: Notification) {
        lastViewportSize = scrollView.contentView.bounds.size
        if state.isFollowing {
            adjust { scrollToBottom() }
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
                highlighted = nil
                send(.tail(rows: Self.tailRows))
            } else if let seq = firstVisibleSeq {
                // Stop the tail trimming rows above the viewport: from now
                // on new entries only raise the "new" count.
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
        let nearTop = visible.location < Self.edgeRows && !window.reachesStart
        let nearBottom = visible.location + visible.length > window.rows.count - Self.edgeRows
            && !window.reachesEnd
        guard nearTop || nearBottom else { return }
        let center = window.rows[min(visible.location + visible.length / 2, window.rows.count - 1)].seq
        if case .around(let seq, _, _) = lastRequest,
           seq.distance(to: center).magnitude < UInt64(Self.edgeRows) {
            return // already asked for about this window
        }
        send(.around(seq: center, before: Self.span, after: Self.span))
    }

    private func send(_ window: WindowRequest) {
        guard window != lastRequest else { return }
        lastRequest = window
        request(window)
    }

    var isAtBottom: Bool {
        let bounds = scrollView.contentView.bounds
        return bounds.maxY >= tableView.frame.height - 1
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

    private func center(_ index: Int) {
        let row = tableView.rect(ofRow: index)
        setTop(row.midY - scrollView.contentView.bounds.height / 2)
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

extension ActivityListController: NSTableViewDataSource, NSTableViewDelegate {
    public func numberOfRows(in tableView: NSTableView) -> Int {
        window.rows.count
    }

    public func tableView(
        _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
    ) -> NSView? {
        let view = tableView.makeView(withIdentifier: ActivityRowView.identifier, owner: nil)
            as? ActivityRowView ?? ActivityRowView()
        let entry = window.rows[row]
        view.explain = explain(entry)
        view.show(entry, highlighted: entry.seq == highlighted)
        return view
    }
}

/// Reports keyboard scrolling (arrows, page keys, Home/End) as the user's.
final class ActivityTableView: NSTableView {
    var onUserKey: (() -> Void)?

    override func keyDown(with event: NSEvent) {
        super.keyDown(with: event)
        onUserKey?()
    }
}
