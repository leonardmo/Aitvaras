import AitvarasCore
import AitvarasTokens
import AppKit
import Observation

/// What the activity screen's overlay shows ("Jump to latest (N new)").
@MainActor
@Observable
public final class ActivityFollowState {
    public internal(set) var isFollowing = true
    public internal(set) var newer: UInt64 = 0
    public internal(set) var total: UInt64 = 0
    /// Its rows came, so an empty list means an empty log.
    public internal(set) var hasLoaded = false
}

/// The activity list: a windowed list of fixed-height rows, newest first,
/// under a title per day.
///
/// The scroll rule (docs/features/chat.md, "Following", turned over):
/// - At the top, the list follows: after every update and every resize
///   the newest row is fully visible.
/// - Scrolled anywhere else, nothing moves: after every update the first
///   visible entry sits at exactly the same pixel, whatever was added or
///   removed above or below it.
///
/// Only the user leaves or rejoins the top. Every scroll the controller
/// doesn't make itself (trackpad, wheel, scroller, keyboard) counts as the
/// user's; resizes and the controller's own scrolls don't.
///
/// Rows have two fixed heights, so a resize never measures anything.
@MainActor
public final class ActivityListController: NSObject {
    public static let rowHeight: CGFloat = 44
    static let dayHeight = AitvarasTokens.Control.heightLg + AitvarasTokens.Space.sm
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
    /// The table's rows: the window's, newest first, and the days' titles.
    enum Item: Hashable {
        case day(Date)
        /// An entry's sequence ID.
        case entry(UInt64)
    }
    private(set) var items: [Item] = []

    private let request: (WindowRequest) -> Void
    /// What explains an entry's command; nil where nothing does.
    var explain: @MainActor (ActivityRow) -> AskExplanation? = { _ in nil }
    /// Decides which day is "Today"; a test sets its own.
    var now: () -> Date = { .now }
    private var lastRequest: WindowRequest
    private var bySeq: [UInt64: ActivityRow] = [:]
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
        // "Today" becomes "Yesterday", or another time zone has other days.
        for name in [Notification.Name.NSCalendarDayChanged, .NSSystemTimeZoneDidChange] {
            NotificationCenter.default.addObserver(self, selector: #selector(dayChanged), name: name, object: nil)
        }
    }

    // MARK: Patches

    /// Applies one batch from the core.
    public func apply(_ patches: [ActivityPatch]) {
        let anchor = state.isFollowing ? nil : captureAnchor()
        let change = window.apply(patches)
        state.newer = window.newer
        state.total = window.total
        state.hasLoaded = true

        adjust {
            if change.touchesRows { update(reset: change.reset) }
            tableView.tile()

            if state.isFollowing {
                setTop(0)
            } else if let seq = pendingReveal, let index = index(of: seq) {
                pendingReveal = nil
                center(index)
            } else if let anchor, let index = index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
        if !state.isFollowing {
            loadMoreIfNearEdge()
        }
    }

    /// Brings the table to the window's rows. Both are windows on the same
    /// log, so what they share is one run; everything around it changes.
    private func update(reset: Bool) {
        let old = items
        let calendar = Calendar.current
        bySeq = Dictionary(window.rows.map { ($0.seq, $0) }, uniquingKeysWith: { $1 })
        items = []
        var day: Date?
        for row in window.rows.reversed() {
            let its = calendar.startOfDay(for: Date(timeIntervalSince1970: TimeInterval(row.createdMs) / 1000))
            if its != day { items.append(.day(its)) }
            day = its
            items.append(.entry(row.seq))
        }
        let first = old.firstIndex { if case .entry(let seq) = $0 { bySeq[seq] != nil } else { false } }
        guard !reset, let first, let start = items.firstIndex(of: old[first]) else {
            tableView.reloadData()
            return
        }
        let shared = zip(old[first...], items[start...]).prefix { $0 == $1 }.count
        tableView.beginUpdates()
        tableView.removeRows(
            at: IndexSet(0..<first).union(IndexSet((first + shared)..<old.count)), withAnimation: [])
        tableView.insertRows(
            at: IndexSet(0..<start).union(IndexSet((start + shared)..<items.count)), withAnimation: [])
        tableView.endUpdates()
        // A neighbour that came or went changes where a day's group ends.
        tableView.enumerateAvailableRowViews { _, index in
            (tableView.view(atColumn: 0, row: index, makeIfNecessary: false) as? ActivityRowView)?.ends = ends(index)
        }
    }

    /// Where an entry is in the table.
    func index(of seq: UInt64) -> Int? {
        bySeq[seq] == nil ? nil : items.firstIndex(of: .entry(seq))
    }

    /// Whether an entry is the first and the last of its day.
    private func ends(_ index: Int) -> GroupEnds {
        func isDay(_ index: Int) -> Bool {
            guard items.indices.contains(index) else { return true }
            if case .day = items[index] { return true } else { return false }
        }
        return .init(top: isDay(index - 1), bottom: isDay(index + 1))
    }

    /// macOS sends this on a background thread. Bound to the main one, the
    /// method would end the app before its first line.
    @objc private nonisolated func dayChanged(_ note: Notification) {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let anchor = state.isFollowing ? nil : captureAnchor()
            adjust {
                update(reset: true)
                tableView.tile()
                if let anchor, let index = index(of: anchor.seq) {
                    setTop(tableView.rect(ofRow: index).minY + anchor.offset)
                }
            }
        }
    }

    // MARK: User actions

    /// "Jump to latest": follow the newest again.
    public func jumpToLatest() {
        pendingReveal = nil
        highlighted = nil
        state.isFollowing = true
        send(.tail(rows: Self.tailRows))
        adjust { setTop(0) }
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
        if let index = index(of: seq) {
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
    /// That is never the user leaving the top.
    @objc private func resized(_ note: Notification) {
        lastViewportSize = scrollView.contentView.bounds.size
        if state.isFollowing {
            adjust { setTop(0) }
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

    /// The user moved the list: follow if they're at the very top,
    /// otherwise hold still and keep rows loaded around the viewport.
    func userScrolled() {
        let follow = isAtTop && window.reachesEnd
        if follow != state.isFollowing {
            state.isFollowing = follow
            if follow {
                highlighted = nil
                send(.tail(rows: Self.tailRows))
            } else if let seq = firstVisibleSeq {
                // Stop the tail trimming rows below the viewport: from now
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
        let nearTop = visible.location < Self.edgeRows && !window.reachesEnd
        let nearBottom = visible.location + visible.length > items.count - Self.edgeRows
            && !window.reachesStart
        guard nearTop || nearBottom,
              let center = entry(from: visible.location + visible.length / 2)?.seq else { return }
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

    var isAtTop: Bool { scrollView.contentView.bounds.minY <= 1 }

    private var firstVisibleSeq: UInt64? { captureAnchor()?.seq }

    /// The entry at a row, or the next one below a day's title.
    private func entry(from index: Int) -> (seq: UInt64, index: Int)? {
        for index in max(0, index)..<max(0, index, items.count) {
            if case .entry(let seq) = items[index] { return (seq, index) }
        }
        return nil
    }

    private struct Anchor {
        let seq: UInt64
        /// From the row's top to the viewport's top.
        let offset: CGFloat
    }

    private func captureAnchor() -> Anchor? {
        let top = scrollView.contentView.bounds.minY
        let row = tableView.row(at: NSPoint(x: 0, y: top))
        guard row >= 0, let (seq, index) = entry(from: row) else { return nil }
        return Anchor(seq: seq, offset: top - tableView.rect(ofRow: index).minY)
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
        items.count
    }

    public func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        if case .day = items[row] { Self.dayHeight } else { Self.rowHeight }
    }

    public func tableView(
        _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
    ) -> NSView? {
        switch items[row] {
        case .day(let day):
            let view = tableView.makeView(withIdentifier: ActivityDayView.identifier, owner: nil)
                as? ActivityDayView ?? ActivityDayView()
            view.show(ActivityWords.day(day, now: now()))
            return view
        case .entry(let seq):
            guard let entry = bySeq[seq] else { return nil }
            let view = tableView.makeView(withIdentifier: ActivityRowView.identifier, owner: nil)
                as? ActivityRowView ?? ActivityRowView()
            view.explain = explain(entry)
            view.ends = ends(row)
            view.show(entry, highlighted: entry.seq == highlighted)
            return view
        }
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
