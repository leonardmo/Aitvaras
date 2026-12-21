import AitvarasCore
import AitvarasTokens
import AppKit
import QuartzCore
import Observation

/// What the chat pane shows around the transcript: "Jump to latest" and
/// the chat's state.
@MainActor
@Observable
public final class TranscriptFollowState {
    public internal(set) var isFollowing = true
    public internal(set) var newer: UInt64 = 0
    public internal(set) var total: UInt64 = 0
    public internal(set) var live = TranscriptLive(state: .seen)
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
    /// How much of the bottom the composer floats over.
    public var bottomInset: CGFloat = 0 {
        didSet {
            guard bottomInset != oldValue else { return }
            adjust {
                scrollView.contentInsets.bottom = bottomInset
                if state.isFollowing { scrollToBottom() }
            }
        }
    }

    private var adjusting = 0
    private var lastViewportSize: NSSize = .zero
    /// Heights at `measuredWidth`, by row `seq`.
    private var heights: [UInt64: CGFloat] = [:]
    private var measuredWidth: CGFloat = 0
    /// How streaming text appears (chat.md, "Streaming answers").
    let motion: TranscriptMotion
    /// The streaming text, while there is any.
    private(set) var answer: StreamingAnswer?
    /// Committed blocks `answer` has.
    var answerCommitted = 0
    /// A stored answer whose reveal is still finishing, by row.
    private(set) var revealing: (seq: UInt64, answer: StreamingAnswer)?
    /// Heights the streaming row and a finishing row show while they ease
    /// toward their measured height.
    private var shownHeights: [RevealRow: CGFloat] = [:]
    private var displayLink: CADisplayLink?
    /// Off in tests, which call `tick` themselves.
    var usesDisplayLink = true
    private var lastFrame: CFTimeInterval?
    /// Row measurements so far (cache misses), for the resize budget.
    private(set) var measurements = 0
    /// The one row temporarily unfolded for Find.
    private(set) var findSeq: UInt64?
    private var findPreview = ""
    private var pendingJump = false
    private var expandedMessages: Set<UInt64> = []
    /// Answers being typed in question cards, by row.
    private var inputs: [UInt64: CardInputs] = [:]
    /// Activity panels, by the row they belong to.
    private(set) var panels: [UInt64: TurnPanelModel] = [:]

    public init(request: @escaping (WindowRequest) -> Void, motion: TranscriptMotion = .instant) {
        self.request = request
        self.motion = motion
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
        table.seqOfRow = { [weak self] row in
            guard let self, row >= 0, row < window.rows.count else { return nil }
            return window.rows[row].seq
        }
        table.rowOfSeq = { [weak self] seq in self?.window.index(of: seq) }
        table.textOfRow = { [weak self] seq in
            guard let self, let row = window.index(of: seq) else { return nil }
            return layout(ofRow: row).plainText
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(boundsChanged),
            name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(resized),
            name: NSView.frameDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(chatSizeChanged),
            name: Appearance.chatSizeChanged, object: nil)
    }

    // MARK: Patches

    /// Rows the table shows: the window, plus streaming text at the end.
    var tableRowCount: Int { window.rows.count + (window.streaming == nil ? 0 : 1) }

    /// Applies one batch from the core.
    public func apply(_ patches: [TranscriptPatch]) {
        let anchor = state.isFollowing ? nil : captureAnchor()
        let before = window.rows.count
        let rowsBefore = window.rows
        let hadStreaming = window.streaming != nil
        let change = window.apply(patches)
        let streamRowChanged = updateAnswer(change)
        state.newer = window.newer
        state.total = window.total
        state.live = window.live
        state.hasLoaded = true

        if change.reset {
            heights.removeAll()
            // A distant Find jump replaces the window, not the chat.
            // Row numbers stay stable, including a question still being answered.
            inputs = inputs.filter { !$0.value.typed.isEmpty || !$0.value.picks.isEmpty || $0.value.sent }
            panels.removeAll()
        }
        // A panel's news redraws the panel, not its row.
        let redraw = change.updated.filter { seq in
            guard let old = rowsBefore.first(where: { $0.seq == seq }),
                  let index = window.index(of: seq) else { return true }
            let new = window.rows[index]
            return old.item != new.item || old.grouped != new.grouped
                || (old.activity == nil) != (new.activity == nil)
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
        }
        for seq in redraw { inputs[seq] = nil }
        if heights.count > 3 * max(window.rows.count, 50) {
            let first = window.rows.first?.seq ?? 0
            let last = window.rows.last?.seq ?? 0
            heights = heights.filter { $0.key >= first && $0.key <= last }
        }

        adjust {
            updatePanels()
            if change.reset {
                tableView.reloadData()
            } else {
                let hasStreaming = window.streaming != nil
                tableView.beginUpdates()
                // The streaming row stays while it streams, so its finished
                // blocks keep their views.
                if hadStreaming, !hasStreaming || change.streamStarted {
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
                if hasStreaming, !hadStreaming || change.streamStarted {
                    tableView.insertRows(at: [window.rows.count], withAnimation: [])
                } else if hasStreaming, streamRowChanged {
                    refresh(.streaming)
                }
                tableView.endUpdates()
                let changed = IndexSet(change.updated.compactMap { window.index(of: $0) })
                if !changed.isEmpty {
                    tableView.noteHeightOfRows(withIndexesChanged: changed)
                    tableView.reloadData(
                        forRowIndexes: IndexSet(redraw.compactMap { window.index(of: $0) }), columnIndexes: [0])
                }
            }
            tableView.tile()
            if state.isFollowing {
                scrollToBottom()
            } else if let anchor, let index = window.index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
        if pendingJump {
            finishFindJump()
        } else if state.isFollowing {
            fillViewport()
        } else {
            loadMoreIfNearEdge()
        }
    }

    // MARK: Activity panels

    private func updatePanels() {
        // A turn that starts above the window has its panel on the first row
        // in it, which changes as the turn goes on.
        let anchors = Dictionary(window.rows.compactMap { row in row.activity.map { (row.seq, $0) } }) { $1 }
        for (seq, activity) in anchors where panels[seq] == nil {
            guard let started = activity.startedMs,
                  let old = panels.first(where: { anchors[$0.key] == nil && $0.value.activity.startedMs == started })
            else { continue }
            panels[old.key] = nil
            heights[old.key] = nil
            old.value.resized = { [weak self] in self?.panelResized(seq) }
            panels[seq] = old.value
        }
        for row in window.rows {
            guard let activity = row.activity else {
                panels[row.seq] = nil
                continue
            }
            if let panel = panels[row.seq] {
                if panel.activity != activity { panel.update(activity) }
            } else {
                let panel = TurnPanelModel(activity)
                panel.resized = { [weak self] in self?.panelResized(row.seq) }
                panels[row.seq] = panel
            }
        }
    }

    /// The user opened or closed a panel, or its plan arrived.
    private func panelResized(_ seq: UInt64) {
        heights[seq] = nil
        // Inside a batch, `apply` does the rest.
        guard adjusting == 0, let index = window.index(of: seq) else { return }
        let anchor = state.isFollowing ? nil : captureAnchorForReveal()
        adjust {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = Motion.allowsMovement ? AitvarasTokens.Duration.standard : 0
                context.timingFunction = CAMediaTimingFunction(name: .easeOut)
                tableView.noteHeightOfRows(withIndexesChanged: [index])
            }
            (tableView.view(atColumn: 0, row: index, makeIfNecessary: false))?.needsLayout = true
            restoreAfterReveal(anchor)
        }
    }

    /// Most rows a tail grows to, to fill the window.
    static let mostTailRows: UInt32 = 1_200

    /// Rows inside panels take no room, so a long turn's last rows may not
    /// fill the window, and then nobody could scroll to the ones before.
    private func fillViewport() {
        guard case .tail(let rows) = lastRequest, rows < Self.mostTailRows,
              let first = window.rows.first, first.seq > 1, window.rows.count >= rows,
              tableView.frame.height < scrollView.contentView.bounds.height + 200
        else { return }
        send(.tail(rows: min(rows * 2, Self.mostTailRows)))
    }

    // MARK: Heights

    private var width: CGFloat { max(1, scrollView.contentView.bounds.width) }

    func layout(ofRow row: Int) -> RowLayout {
        if let reveal = revealAnswer(ofRow: row) {
            return reveal.layout().layout
        }
        if row < window.rows.count {
            let entry = window.rows[row]
            let selected = entry.seq == findSeq
            var layout = entry.grouped && !selected
                ? RowLayout(parts: [])
                : TranscriptLayouts.layout(
                    entry.item, actions: actions, inputs: inputs(for: entry.seq), seq: entry.seq,
                    expanded: selected || expandedMessages.contains(entry.seq)
                ) { [weak self] in
                    guard let self, let index = window.index(of: entry.seq) else { return }
                    expandedMessages.formSymmetricDifference([entry.seq])
                    panelResized(entry.seq)
                    tableView.reloadData(forRowIndexes: [index], columnIndexes: [0])
                }
            if selected, !findPreview.isEmpty {
                // Some hits are in a long argument, a panel lead or a
                // reasoning summary that the ordinary row abbreviates.
                layout.parts.insert(.text(RowStyle.caption(
                    "Match · " + findPreview, color: AitvarasTokens.Color.Text.link)), at: 0)
            }
            layout.panel = panels[entry.seq]
            return layout
        }
        return RowLayout(parts: [])
    }

    private func inputs(for seq: UInt64) -> CardInputs {
        if let existing = inputs[seq] { return existing }
        let created = CardInputs()
        inputs[seq] = created
        return created
    }

    func height(ofRow row: Int) -> CGFloat {
        if width != measuredWidth {
            heights.removeAll()
            measuredWidth = width
        }
        if let key = revealRow(ofRow: row), let answer = revealAnswer(ofRow: row) {
            if let shown = shownHeights[key] { return shown }
            let before = answer.measurements
            let height = answer.height(width: width)
            measurements += answer.measurements - before
            return height
        }
        if row >= window.rows.count {
            return 0
        }
        let seq = window.rows[row].seq
        if let height = heights[seq] { return height }
        measurements += 1
        let height = layout(ofRow: row).height(width: width)
        heights[seq] = height
        return height
    }

    // MARK: User actions

    /// Only explicit navigation moves the viewport. An arriving window
    /// completes the jump once, even when streaming keeps updating it.
    func showMatch(_ seq: UInt64, preview: String) {
        setMatch(seq, preview: preview)
        pendingJump = true
        if window.index(of: seq) == nil {
            send(.around(seq: seq, before: Self.span, after: Self.span))
        } else {
            finishFindJump()
        }
    }

    /// A running tool can change its output while the same row still matches.
    func refreshMatch(_ seq: UInt64, preview: String) {
        if findSeq == seq { setMatch(seq, preview: preview) }
    }

    private func finishFindJump() {
        guard let seq = findSeq, let index = window.index(of: seq) else { return }
        pendingJump = false
        adjust { setTop(tableView.rect(ofRow: index).minY) }
        state.isFollowing = isAtBottom && window.reachesEnd
        if state.isFollowing {
            send(.tail(rows: Self.tailRows))
        } else {
            send(.around(seq: seq, before: Self.span, after: Self.span))
        }
    }

    func clearMatch() {
        if pendingJump {
            pendingJump = false
            if state.isFollowing {
                send(.tail(rows: Self.tailRows))
            } else if let seq = firstVisibleSeq {
                requestAround(seq)
            }
        }
        setMatch(nil, preview: "")
    }

    private func setMatch(_ seq: UInt64?, preview: String) {
        guard seq != findSeq || preview != findPreview else { return }
        let anchor = state.isFollowing ? nil : captureAnchorForReveal()
        let changed = IndexSet([findSeq, seq].compactMap { $0 }.compactMap { window.index(of: $0) })
        if let old = findSeq { heights[old] = nil }
        if let seq {
            heights[seq] = nil
            if revealing?.seq == seq { endReveal() }
        }
        findSeq = seq
        findPreview = preview
        guard !changed.isEmpty else { return }
        adjust {
            tableView.noteHeightOfRows(withIndexesChanged: changed)
            tableView.reloadData(forRowIndexes: changed, columnIndexes: [0])
            restoreAfterReveal(anchor)
        }
    }

    /// "Jump to latest": follow the end again.
    public func jumpToLatest() {
        pendingJump = false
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

    /// ⌘+ / ⌘− / ⌘0: every row in the window is measured again in the new
    /// size. The row at the top stays at the top (or the end stays in
    /// view while following), like a resize.
    @objc func chatSizeChanged(_ note: Notification?) {
        let anchor = state.isFollowing ? nil : captureAnchor()
        heights.removeAll()
        shownHeights.removeAll()
        answer?.rebuildInCurrentSize()
        revealing?.answer.rebuildInCurrentSize()
        adjust {
            tableView.reloadData()
            tableView.tile()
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
                requestAround(seq)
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
        requestAround(center)
    }

    /// The rows around `seq`, always with all that are visible: hidden rows
    /// take no room, so hundreds can lie between the first and the last.
    private func requestAround(_ seq: UInt64) {
        let visible = tableView.rows(in: scrollView.contentView.bounds)
        let rows = window.rows.indices.clamped(to: visible.location..<(visible.location + visible.length))
        let first = rows.isEmpty ? seq : min(seq, window.rows[rows.lowerBound].seq)
        let last = rows.isEmpty ? seq : max(seq, window.rows[rows.upperBound - 1].seq)
        send(.around(
            seq: seq, before: Self.span + UInt32(clamping: seq - first),
            after: Self.span + UInt32(clamping: last - seq)))
    }

    private func send(_ window: WindowRequest) {
        guard window != lastRequest else { return }
        lastRequest = window
        request(window)
    }

    var isAtBottom: Bool {
        scrollView.contentView.bounds.maxY >= contentHeight - 1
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

    /// The rows and the room below them. The table itself is at least as
    /// high as the view, so a short chat's is higher than this.
    private var contentHeight: CGFloat {
        let rows = tableView.numberOfRows
        return (rows > 0 ? tableView.rect(ofRow: rows - 1).maxY : 0) + bottomInset
    }

    private func scrollToBottom() {
        setTop(contentHeight - scrollView.contentView.bounds.height)
    }

    private func setTop(_ y: CGFloat) {
        let maxTop = max(0, contentHeight - scrollView.contentView.bounds.height)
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

    // MARK: Reveal state (TranscriptReveal.swift)

    func startAnswer() {
        answer = StreamingAnswer(color: AitvarasTokens.Color.Text.secondary)
        answerCommitted = 0
        shownHeights[.streaming] = nil
    }

    func endAnswer() {
        answer = nil
        answerCommitted = 0
        shownHeights[.streaming] = nil
    }

    func setRevealing(_ reveal: (seq: UInt64, answer: StreamingAnswer)) {
        revealing = reveal
    }

    func endReveal() {
        if let revealing { shownHeights[.row(revealing.seq)] = nil }
        revealing = nil
    }

    func shownHeight(_ key: RevealRow) -> CGFloat? { shownHeights[key] }

    func setShownHeight(_ height: CGFloat?, for key: RevealRow) {
        shownHeights[key] = height
    }

    var hasShownHeights: Bool { !shownHeights.isEmpty }

    func forgetHeight(_ seq: UInt64) {
        heights[seq] = nil
    }

    func captureAnchorForReveal() -> (seq: UInt64, offset: CGFloat)? {
        captureAnchor().map { ($0.seq, $0.offset) }
    }

    func adjustForReveal(_ body: () -> Void) {
        adjust(body)
    }

    func restoreAfterReveal(_ anchor: (seq: UInt64, offset: CGFloat)?) {
        tableView.tile()
        if state.isFollowing {
            scrollToBottom()
        } else if let anchor, let index = window.index(of: anchor.seq) {
            setTop(tableView.rect(ofRow: index).minY + anchor.offset)
        }
    }

    var hasDisplayLink: Bool { displayLink != nil }

    func startDisplayLink() {
        let link = scrollView.displayLink(target: self, selector: #selector(frame(_:)))
        link.add(to: .main, forMode: .common)
        displayLink = link
        lastFrame = nil
    }

    func stopFrames() {
        displayLink?.invalidate()
        displayLink = nil
        lastFrame = nil
    }

    @objc private func frame(_ link: CADisplayLink) {
        let now = link.timestamp
        // A long gap (the window was hidden) counts as one frame.
        let seconds = lastFrame.map { min(0.05, max(0, now - $0)) } ?? 1.0 / 60
        lastFrame = now
        tick(seconds)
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
        if let answer = revealAnswer(ofRow: row) {
            show(answer, in: view)
            return view
        }
        view.show(layout(ofRow: row))
        return view
    }
}

/// Reports keyboard scrolling as the user's, and selects text across rows
/// (T1, `TranscriptSelection`).
final class TranscriptTableView: NSTableView {
    var onUserKey: (() -> Void)?
    /// The row's `seq`, and the row of a `seq`.
    var seqOfRow: (Int) -> UInt64? = { _ in nil }
    var rowOfSeq: (UInt64) -> Int? = { _ in nil }
    /// A row's text, for copying it while it's out of view.
    var textOfRow: (UInt64) -> String? = { _ in nil }
    let selection = TranscriptSelection()

    override func keyDown(with event: NSEvent) {
        super.keyDown(with: event)
        onUserKey?()
    }

    // MARK: Selecting text

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        guard let event = NSApp.currentEvent, event.type == .leftMouseDown, event.clickCount == 1,
              event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
              let field = hit as? NSTextField, field.isSelectable, !field.isEditable,
              field.isDescendant(of: self),
              !TranscriptSelection.hasLink(in: field, at: field.convert(point, from: superview))
        else { return hit }
        return self
    }

    override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        guard let start = position(at: point, clamped: false) else {
            selection.clear()
            super.mouseDown(with: event)
            return
        }
        window?.makeFirstResponder(self)
        selection.start(at: start)
        while let next = window?.nextEvent(matching: [.leftMouseDragged, .leftMouseUp]) {
            if next.type == .leftMouseUp { break }
            autoscroll(with: next)
            if let focus = position(at: convert(next.locationInWindow, from: nil), clamped: true) {
                selection.extend(to: focus)
                selection.apply(visibleFields(), rowIndex: rowOfSeq)
            }
        }
    }

    @objc func copy(_ sender: Any?) {
        guard !selection.isEmpty, let (start, end) = selection.ordered(rowIndex: rowOfSeq),
              let first = rowOfSeq(start.seq), let last = rowOfSeq(end.seq) else { return }
        let seqs = (first...last).compactMap(seqOfRow)
        let text = selection.text(rows: seqs, rowIndex: rowOfSeq, whole: textOfRow)
        guard !text.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(copy(_:)) { return !selection.isEmpty }
        return super.validateUserInterfaceItem(item)
    }

    /// The visible rows' text fields, in reading order.
    private func visibleFields() -> [(seq: UInt64, row: Int, fields: [NSTextField])] {
        let rows = self.rows(in: visibleRect)
        guard rows.length > 0 else { return [] }
        return (rows.location..<(rows.location + rows.length)).compactMap { row in
            guard let seq = seqOfRow(row), let cell = view(atColumn: 0, row: row, makeIfNecessary: false) else {
                return nil
            }
            return (seq, row, Self.fields(in: cell).sorted { a, b in
                let fa = convert(a.bounds, from: a), fb = convert(b.bounds, from: b)
                return (fa.minY, fa.minX) < (fb.minY, fb.minX)
            })
        }
    }

    private static func fields(in view: NSView) -> [NSTextField] {
        view.subviews.flatMap { sub -> [NSTextField] in
            if let field = sub as? NSTextField, field.isSelectable, !field.isEditable, !field.isHidden {
                return [field]
            }
            return fields(in: sub)
        }
    }

    /// Where `point` (in the table) falls in the text. Clamped, a point
    /// between or beside fields lands on the nearest edge in reading order.
    private func position(at point: NSPoint, clamped: Bool) -> TranscriptSelection.Position? {
        let rows = visibleFields()
        var last: TranscriptSelection.Position?
        for entry in rows {
            for (ordinal, field) in entry.fields.enumerated() {
                let frame = convert(field.bounds, from: field)
                if point.y < frame.minY {
                    return clamped ? TranscriptSelection.Position(seq: entry.seq, field: ordinal, index: 0) : nil
                }
                if point.y <= frame.maxY, clamped || frame.contains(point) {
                    let index = TranscriptSelection.index(in: field, at: field.convert(point, from: self))
                    return TranscriptSelection.Position(seq: entry.seq, field: ordinal, index: index)
                }
                last = TranscriptSelection.Position(
                    seq: entry.seq, field: ordinal, index: field.attributedStringValue.length)
            }
        }
        return clamped ? last : nil
    }
}
