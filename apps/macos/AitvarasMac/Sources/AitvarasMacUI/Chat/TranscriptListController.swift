import AitvarasCore
import AitvarasTokens
import AppKit
import QuartzCore
import Observation
import SwiftUI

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
    let tableView: TranscriptTableView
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
    /// The line a resize keeps where it is.
    private var reading: Reading?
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
    /// Activity panels, by their turn's first row.
    private(set) var panels: [UInt64: TurnPanelModel] = [:]
    /// Their views: a panel moves down as the work goes on, and must not
    /// start over in each row.
    private var panelViews: [UInt64: PanelHost] = [:]
    private let panelMemory: PanelMemory
    /// Turns whose details the user opened.
    private var openDetails: Set<UInt64> = []
    /// What a row shows besides its own item, by `seq`.
    private(set) var placements: [UInt64: Placement] = [:]
    /// Panels that changed their height inside a batch.
    private var resizedPanels: Set<UInt64> = []
    /// Everything that waits for the user, in the order it shows.
    let waiting = WaitingCards()
    /// The cards that aren't part of the transcript, below its end.
    private var footer: NSHostingView<AnyView>?
    private(set) var footerHeight: CGFloat = 0

    public convenience init(request: @escaping (WindowRequest) -> Void, motion: TranscriptMotion = .instant) {
        self.init(request: request, motion: motion, panels: PanelMemory())
    }

    init(request: @escaping (WindowRequest) -> Void, motion: TranscriptMotion, panels: PanelMemory) {
        self.request = request
        panelMemory = panels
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

        let scroll = TranscriptScrollView()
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
        scroll.resizing = { [weak self] change in
            guard let self else { return change() }
            keepEnd(during: change)
        }
        table.onUserKey = { [weak self] in self?.userScrolled() }
        table.seqOfRow = { [weak self] row in
            self?.seq(ofRow: row)
        }
        table.fieldsOfRow = { [weak self] seq in
            guard let self, let row = self.row(ofSeq: seq) else { return nil }
            return layout(ofRow: row).fields
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(boundsChanged),
            name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(resized),
            name: NSView.frameDidChangeNotification, object: scroll.contentView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(chatSizeWillChange),
            name: Appearance.chatSizeWillChange, object: nil)
        NotificationCenter.default.addObserver(
            self, selector: #selector(chatSizeChanged),
            name: Appearance.chatSizeChanged, object: nil)
    }

    // MARK: Patches

    /// Rows with text: the window, plus streaming text at the end.
    private var textRowCount: Int { window.rows.count + (window.streaming == nil ? 0 : 1) }

    /// Rows the table shows: those and the cards below them.
    var tableRowCount: Int { textRowCount + (footer == nil ? 0 : 1) }

    /// Streaming text has the number its message will be stored under, so a
    /// selection in it stays.
    private func seq(ofRow row: Int) -> UInt64? {
        guard row >= 0, row < textRowCount else { return nil }
        return row < window.rows.count ? window.rows[row].seq : (window.rows.last?.seq ?? 0) + 1
    }

    private func row(ofSeq seq: UInt64) -> Int? {
        window.index(of: seq) ?? (self.seq(ofRow: window.rows.count) == seq ? window.rows.count : nil)
    }

    /// Applies one batch from the core.
    public func apply(_ patches: [TranscriptPatch]) {
        defer { tableView.showSelection() }
        keepSelectedRows(leavingWith: patches)
        let anchor = state.isFollowing ? nil : captureAnchor()
        let before = window.rows.count
        let rowsBefore = window.rows
        let hadStreaming = window.streaming != nil
        let change = window.apply(patches)
        let appearing = revealing?.seq
        let streamRowChanged = updateAnswer(change)
        state.newer = window.newer
        state.total = window.total
        state.live = window.live
        state.hasLoaded = true

        if change.reset {
            heights.removeAll()
            // A distant Find jump replaces the window, not the chat.
            // Row numbers stay stable, including a question still being answered.
            inputs = inputs.filter { !$0.value.typed.isEmpty || !$0.value.picks.isEmpty || $0.value.sent
                || $0.value.explaining.state != .none }
            panels.removeAll()
            panelViews.removeAll()
        }
        // A panel's news redraws the panel, not its row.
        var redraw = change.updated.filter { seq in
            guard let old = rowsBefore.first(where: { $0.seq == seq }),
                  let index = window.index(of: seq) else { return true }
            let new = window.rows[index]
            return old.item != new.item
        }
        // The next answer came before this one had appeared, as in a covered
        // window, which draws no frames: it shows whole now.
        if let appearing, revealing?.seq != appearing {
            redraw.insert(appearing)
            heights[appearing] = nil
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
        for seq in redraw {
            let old = rowsBefore.first { $0.seq == seq }?.item
            let new = window.index(of: seq).map { window.rows[$0].item }
            let same = if let old, let new { Self.sameCommand(old, new) } else { false }
            // A running command's next output changes nothing about what it does.
            inputs[seq] = same ? inputs[seq].map { CardInputs(keeping: $0.explaining) } : nil
        }
        // Where the panel and the details are now. A row that only gets or
        // loses the panel keeps what the user typed into it.
        var moved: (redraw: Set<UInt64>, resize: Set<UInt64>) = ([], [])
        adjust { moved = updatePlacements() }
        offerReview()
        // What is at the top now is what the user reads, once its row is
        // another or the list goes on where it ended.
        if let kept = reading, change.reset || kept.stopped || redraw.contains(kept.seq)
            || moved.redraw.contains(kept.seq) || moved.resize.contains(kept.seq)
            // The streaming text was stored, maybe inside a panel.
            || window.rows.suffix(change.appended).contains(where: { $0.seq == kept.seq }) {
            reading = nil
        }
        if heights.count > 3 * max(window.rows.count, 50) {
            let first = window.rows.first?.seq ?? 0
            let last = window.rows.last?.seq ?? 0
            heights = heights.filter { $0.key >= first && $0.key <= last }
        }

        adjust {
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
                let changed = moved.redraw.union(moved.resize).union(change.updated).union(redraw)
                if !changed.isEmpty {
                    tableView.noteHeightOfRows(withIndexesChanged: indexes(of: changed))
                    tableView.reloadData(
                        forRowIndexes: indexes(of: moved.redraw.union(redraw)), columnIndexes: [0])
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

    /// A selection reaches further than the window: rows that leave it are
    /// copied from what they said.
    private func keepSelectedRows(leavingWith patches: [TranscriptPatch]) {
        let selection = tableView.selection
        func keep(_ rows: Range<Int>, above: Bool) {
            for row in rows.clamped(to: window.rows.indices) {
                let seq = window.rows[row].seq
                if selection.needs(seq, leavingAbove: above) { selection.keep(seq, layout(ofRow: row).fields) }
            }
        }
        let count = window.rows.count
        for patch in patches {
            switch patch {
            case .trimFront(let gone): keep(0..<Int(gone), above: true)
            case .trimBack(let gone): keep(max(0, count - Int(gone))..<count, above: false)
            case .reset:
                // Streaming text goes with a jump too.
                if window.streaming != nil, let seq = seq(ofRow: count), selection.covers(seq) {
                    selection.keep(seq, layout(ofRow: count).fields)
                }
                for row in 0..<count where selection.covers(window.rows[row].seq) { keep(row..<row + 1, above: true) }
            default: break
            }
        }
    }

    // MARK: Activity panels

    /// What a row shows besides its own item.
    struct Placement: Equatable {
        var hidden = false
        /// The turn whose panel is below the row.
        var panel: UInt64?
        /// Whether it is a card that waits for the user.
        var waits = false
    }

    private func indexes(of seqs: Set<UInt64>) -> IndexSet { IndexSet(seqs.compactMap { window.index(of: $0) }) }

    /// Finds every panel's place and the rows it stands for (activity-panel.md,
    /// "Place"). Returns the rows that look different now, and those that
    /// only have another height. Drops what was measured of them.
    private func updatePlacements() -> (redraw: Set<UInt64>, resize: Set<UInt64>) {
        var next: [UInt64: Placement] = [:]
        next.reserveCapacity(window.rows.count)
        var turn: UInt64?
        var turns: Set<UInt64> = []
        for row in window.rows {
            var placement = next[row.seq] ?? Placement()
            if let activity = row.activity {
                // A turn that starts above the window has its activity on
                // the first row in it.
                let key = activity.first == 0 ? row.seq : activity.first
                turn = key
                turns.insert(key)
                updatePanel(key, activity)
                let place = activity.below == 0 ? row.seq : activity.below
                if place == row.seq { placement.panel = key } else { next[place, default: Placement()].panel = key }
            } else if HandedWords.startsTurn(row.item) {
                turn = nil
            }
            let open = turn.map { openDetails.contains($0) } ?? false
            placement.hidden = row.details ? !open : row.grouped
            placement.waits = TranscriptLayouts.waits(row.item) && !placement.hidden
            next[row.seq] = placement
        }
        for gone in panels.keys where !turns.contains(gone) {
            panels[gone] = nil
            panelViews[gone] = nil
        }
        var redraw: Set<UInt64> = [], resize: Set<UInt64> = []
        for row in window.rows {
            let new = next[row.seq] ?? Placement()
            if let old = placements[row.seq], old.hidden != new.hidden || old.panel != new.panel {
                redraw.insert(row.seq)
            }
            if let panel = new.panel, resizedPanels.contains(panel) { resize.insert(row.seq) }
        }
        resizedPanels = []
        placements = next
        // "1 of 3" may take room in a card's head.
        let cards = window.rows.map(\.seq).filter { next[$0]?.waits == true }
        if waiting.update(rows: cards) { resize.formUnion(cards) }
        for seq in redraw.union(resize) { heights[seq] = nil }
        return (redraw, resize)
    }

    /// What shows, top to bottom: a row's number, or "turn" and its first
    /// row for a panel. For tests (design/turns.json).
    var shown: [String] {
        window.rows.flatMap { row in
            let placement = placements[row.seq]
            return [placement?.hidden == true ? nil : "\(row.seq)", placement?.panel.map { "turn \($0)" }].compactMap { $0 }
        }
    }

    private func updatePanel(_ key: UInt64, _ activity: TurnActivity) {
        if let panel = panels[key] {
            if panel.activity != activity { panel.update(activity) }
            return
        }
        let panel = TurnPanelModel(activity, memory: panelMemory)
        panel.detailsOpen = openDetails.contains(key)
        panel.resized = { [weak self] in self?.panelResized(key) }
        panel.toggleDetails = { [weak self] in self?.toggleDetails(key) }
        panel.stopAndContinue = actions.stopAndContinue
        panel.startReview = actions.startReview
        panels[key] = panel
    }

    private func panelView(_ key: UInt64) -> NSView? {
        guard let panel = panels[key] else { return nil }
        if let view = panelViews[key], !view.wasAway { return view }
        let view = PanelHost(rootView: TurnPanel(model: panel))
        view.sizingOptions = []
        panelViews[key] = view
        return view
    }

    /// Review stands in the last answer's box only.
    private func offerReview() {
        let last = window.newer > 0 ? nil : window.rows.last { $0.activity != nil || HandedWords.startsTurn($0.item) }
            .flatMap { row in row.activity.map { $0.first == 0 ? row.seq : $0.first } }
        for (key, panel) in panels {
            let offer = key == last ? window.live.reviewOffer : nil
            if panel.reviewOffer != offer { panel.reviewOffer = offer }
        }
    }

    /// The row a turn's panel is below, if it's in the window.
    func row(ofPanel key: UInt64) -> Int? {
        window.rows.firstIndex { placements[$0.seq]?.panel == key }
    }

    /// The user opened or closed a panel, or its plan arrived.
    private func panelResized(_ key: UInt64) {
        // Inside a batch, `apply` does the rest.
        guard adjusting == 0, let index = row(ofPanel: key) else {
            resizedPanels.insert(key)
            return
        }
        rowResized(index)
    }

    private func rowResized(_ index: Int) {
        heights[window.rows[index].seq] = nil
        if reading?.seq == window.rows[index].seq { reading = nil }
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

    /// A command's explanation came, or is on its way. A card redraws itself;
    /// a plain row doesn't.
    private func explained(_ seq: UInt64) {
        guard let index = window.index(of: seq) else { return }
        rowResized(index)
        if !TranscriptLayouts.waits(window.rows[index].item) {
            tableView.reloadData(forRowIndexes: [index], columnIndexes: [0])
        }
    }

    /// Shows or hides a turn's rows. The panel stays where it is on screen,
    /// so the button does too, unless a long answer hides all that opened.
    func toggleDetails(_ key: UInt64) {
        reading = nil
        openDetails.formSymmetricDifference([key])
        panels[key]?.detailsOpen = openDetails.contains(key)
        let top = scrollView.contentView.bounds.minY
        let before = row(ofPanel: key).map { tableView.rect(ofRow: $0).maxY - top }
        let moved = updatePlacements()
        let rows = indexes(of: moved.redraw.union(moved.resize))
        adjust {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0
                tableView.noteHeightOfRows(withIndexesChanged: rows)
            }
            tableView.reloadData(forRowIndexes: rows, columnIndexes: [0])
            tableView.tile()
            if let before, let index = row(ofPanel: key) {
                setTop(tableView.rect(ofRow: index).maxY - before)
            }
            let opened = work(of: key)
            if let first = opened.first, !opened.contains(where: { tableView.rect(ofRow: $0).intersects(scrollView.contentView.bounds) }) {
                setTop(tableView.rect(ofRow: first).minY)
            }
        }
        // The list may end elsewhere now.
        userScrolled()
        fillViewport()
        tableView.showSelection()
    }

    /// A turn's details in the window, while they are open: those above its
    /// answer, if there are any.
    private func work(of key: UInt64) -> [Int] {
        guard openDetails.contains(key) else { return [] }
        var turn: UInt64?
        var answer = 0
        let details = window.rows.indices.filter { index in
            let row = window.rows[index]
            if let activity = row.activity {
                turn = activity.first == 0 ? row.seq : activity.first
            } else if HandedWords.startsTurn(row.item) {
                turn = nil
            }
            guard turn == key else { return false }
            if !row.details, placements[row.seq]?.hidden == false { answer = index }
            return row.details
        }
        let above = details.filter { $0 < answer }
        return above.isEmpty ? details : above
    }

    // MARK: Cards below the transcript

    /// Shows `view` after the last row, or nothing. `cards` of them wait for
    /// the user.
    func setFooter(_ view: AnyView?, cards: Int) {
        let had = footer != nil
        // Before the row is gone: its place is still the old one.
        let anchor = state.isFollowing ? nil : captureAnchorForReveal()
        if let view {
            // Its own height, whatever the row has.
            let measured = AnyView(view
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { [weak self] in self?.footerResized($0) }
                .frame(maxHeight: .infinity, alignment: .top))
            if let footer {
                footer.rootView = measured
            } else {
                let host = NSHostingView(rootView: measured)
                host.sizingOptions = []
                footer = host
                // The table only draws rows with a height; from then on the
                // view tells its own.
                footerHeight = ceil(NSHostingController(rootView: view.fixedSize(horizontal: false, vertical: true))
                    .sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height)
            }
        } else {
            footer = nil
            footerHeight = 0
        }
        // "1 of 3" may take room in the other cards' heads.
        var resized: Set<UInt64> = []
        if waiting.update(footer: cards) {
            resized = Set(window.rows.map(\.seq).filter { placements[$0]?.waits == true })
            for seq in resized { heights[seq] = nil }
        }
        guard had != (footer != nil) || !resized.isEmpty else { return }
        // A table that hasn't loaded its rows yet counts them now, with this
        // one: it can't be inserted into them.
        guard tableView.numberOfRows == textRowCount + (had ? 1 : 0) else {
            adjust { tableView.reloadData() }
            return
        }
        adjust {
            if had, footer == nil {
                tableView.removeRows(at: [textRowCount], withAnimation: [])
            } else if !had, footer != nil {
                tableView.insertRows(at: [textRowCount], withAnimation: [])
            }
            tableView.noteHeightOfRows(withIndexesChanged: indexes(of: resized))
            restoreAfterReveal(anchor)
        }
    }

    private func footerResized(_ height: CGFloat) {
        let height = ceil(height)
        guard footer != nil, height != footerHeight else { return }
        footerHeight = height
        let anchor = state.isFollowing ? nil : captureAnchorForReveal()
        adjust {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0
                tableView.noteHeightOfRows(withIndexesChanged: [textRowCount])
            }
            restoreAfterReveal(anchor)
        }
    }

    private func isFooter(_ row: Int) -> Bool { footer != nil && row == textRowCount }

    /// Most rows a tail grows to by itself, to fill the window.
    static let mostTailRows: UInt32 = 5_000

    /// Rows inside panels take no room, so a long turn's last rows may not
    /// fill the window, and then nobody could scroll to the ones before.
    /// Early enough that a working turn's calls never push rows off the
    /// screen before more are there.
    private func fillViewport() {
        guard case .tail(let rows) = lastRequest, rows < Self.mostTailRows,
              let first = window.rows.first, first.seq > 1, window.rows.count >= rows,
              contentHeight < scrollView.contentView.bounds.height + margin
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
            let placement = placements[entry.seq]
            var layout = placement?.hidden == true && !selected
                ? RowLayout(parts: [])
                : TranscriptLayouts.layout(
                    entry.item, actions: actions, inputs: inputs(for: entry.seq), seq: entry.seq,
                    expanded: selected || expandedMessages.contains(entry.seq),
                    toggle: { [weak self] in
                        guard let self, let index = window.index(of: entry.seq) else { return }
                        expandedMessages.formSymmetricDifference([entry.seq])
                        rowResized(index)
                        tableView.reloadData(forRowIndexes: [index], columnIndexes: [0])
                    },
                    resized: { [weak self] in self?.explained(entry.seq) })
            if selected, !findPreview.isEmpty {
                // Some hits are in a long argument, a panel lead or a
                // reasoning summary that the ordinary row abbreviates.
                layout.parts.insert(.text(RowStyle.caption(
                    "Match: " + findPreview, color: AitvarasTokens.Color.Text.link)), at: 0)
            }
            if placement?.waits == true { layout.count(waiting, .row(entry.seq)) }
            layout.panel = placement?.panel.flatMap { panels[$0] }
            return layout
        }
        return RowLayout(parts: [])
    }

    private static func sameCommand(_ old: TranscriptItem, _ new: TranscriptItem) -> Bool {
        switch (old, new) {
        case (.tool(let name, let summary, _, _, _, _, _, _, _, _, _, _),
              .tool(let newName, let newSummary, _, _, _, _, _, _, _, _, _, _)):
            name == newName && summary == newSummary
        case (.approval(_, let card?, _, _, _, _, _, _, _, _, _, _, _, _, _), .approval(_, let newCard, _, _, _, _, _, _, _, _, _, _, _, _, _)):
            card == newCard
        default: false
        }
    }

    func inputs(for seq: UInt64) -> CardInputs {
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
            return isFooter(row) ? max(footerHeight, 1) : 0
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
            requestTail()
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
        reading = nil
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

    /// A new size of the scroll view. While it is laid out AppKit puts the
    /// list inside its rows once more, without the room for the composer, after
    /// `resized` has put it at the end. Taken for the user's scrolling, that
    /// opened a chat with a tall card anywhere but at its end.
    private func keepEnd(during change: () -> Void) {
        guard state.isFollowing else { return change() }
        adjust {
            change()
            if state.isFollowing { scrollToBottom() }
        }
    }

    /// The viewport changed size. Never the user leaving the bottom.
    @objc private func resized(_ note: Notification) {
        let size = scrollView.contentView.bounds.size
        let widthChanged = size.width != lastViewportSize.width
        // Heights are still those of the old width here. Only another width
        // wraps the text anew; another height leaves the top where it is.
        let reading = state.isFollowing || !widthChanged ? nil : captureReading()
        let anchor = state.isFollowing || widthChanged ? nil : captureAnchor()
        lastViewportSize = size
        adjust {
            if widthChanged, tableRowCount > 0 {
                tableView.noteHeightOfRows(withIndexesChanged: IndexSet(0..<tableRowCount))
            }
            if state.isFollowing {
                scrollToBottom()
            } else if let reading {
                restore(reading)
            } else if let anchor, let index = window.index(of: anchor.seq) {
                setTop(tableView.rect(ofRow: index).minY + anchor.offset)
            }
        }
    }

    /// The line at the viewport's top, and where a resize left the viewport
    /// for it.
    private struct Reading {
        let seq: UInt64
        let place: ReadingPlace
        /// From the row's top to the viewport's.
        var offset: CGFloat
        /// The list ended before the line got to the top.
        var stopped = false
    }

    /// What was read before the text size changes.
    private var readingBefore: Reading?

    private func captureReading() -> Reading? {
        let top = scrollView.contentView.bounds.minY
        // The same character through a whole drag: the line it is on starts
        // elsewhere in each width, so a new one each time would wander off.
        if let reading, let row = row(ofSeq: reading.seq),
           abs(top - tableView.rect(ofRow: row).minY - reading.offset) < 0.5 {
            return reading
        }
        let row = tableView.row(at: NSPoint(x: 0, y: top))
        guard let seq = seq(ofRow: row) else { return nil }
        let offset = top - tableView.rect(ofRow: row).minY
        return Reading(seq: seq, place: layout(ofRow: row).place(at: offset, width: measuredWidth), offset: offset)
    }

    private func restore(_ kept: Reading) {
        guard let row = row(ofSeq: kept.seq) else { return }
        let start = tableView.rect(ofRow: row).minY
        let wanted = start + layout(ofRow: row).top(of: kept.place, width: width)
        setTop(wanted)
        // Near the end it may not get there; until something else changes
        // the place is still that one.
        let top = scrollView.contentView.bounds.minY
        reading = Reading(seq: kept.seq, place: kept.place, offset: top - start, stopped: abs(top - wanted) > 0.5)
    }

    /// The line at the top is looked for while its text is laid out as it shows.
    @objc private func chatSizeWillChange(_ note: Notification) {
        readingBefore = state.isFollowing ? nil : captureReading()
    }

    /// ⌘+ / ⌘− / ⌘0: every row in the window is measured again in the new
    /// size. The line at the top stays at the top (or the end stays in
    /// view while following), like a resize (#554).
    @objc func chatSizeChanged(_ note: Notification?) {
        let kept = state.isFollowing ? nil : readingBefore
        (reading, readingBefore) = (nil, nil)
        heights.removeAll()
        shownHeights.removeAll()
        answer?.rebuildInCurrentSize()
        revealing?.answer.rebuildInCurrentSize()
        adjust {
            tableView.reloadData()
            tableView.tile()
            if state.isFollowing {
                scrollToBottom()
            } else if let kept {
                restore(kept)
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
        tableView.showSelection()
    }

    /// The user moved the list: follow if they're at the very end,
    /// otherwise hold still and keep rows loaded around the viewport.
    func userScrolled() {
        let follow = isAtBottom && window.reachesEnd
        if follow != state.isFollowing {
            state.isFollowing = follow
            if follow {
                requestTail()
            } else if let seq = firstVisibleSeq {
                requestAround(seq)
            }
        }
        if !follow {
            loadMoreIfNearEdge()
        }
    }

    /// Points kept loaded beyond the viewport on each side. Rows inside
    /// panels take no room, so a count of rows alone says little about how
    /// far the user can scroll.
    private var margin: CGFloat { max(2_000, 2 * scrollView.contentView.bounds.height) }

    private func loadMoreIfNearEdge() {
        let visible = visibleRows
        guard !visible.isEmpty, let first = window.rows.first?.seq, let last = window.rows.last?.seq else { return }
        let bounds = scrollView.contentView.bounds
        let nearTop = first > 1 && (visible.lowerBound < Self.edgeRows || bounds.minY < margin)
        let nearBottom = !window.reachesEnd
            && (visible.upperBound > window.rows.count - Self.edgeRows
                || contentHeight - bottomInset - bounds.maxY < margin)
        // What was asked for already is on its way.
        let asked = askedRange
        guard nearTop && asked.lowerBound >= first || nearBottom && asked.upperBound <= last else { return }
        requestAround(window.rows[visible.lowerBound + visible.count / 2].seq, up: nearTop, down: nearBottom)
    }

    /// The rows the last request covers.
    private var askedRange: ClosedRange<UInt64> {
        switch lastRequest {
        case .tail(let rows):
            return (state.total > UInt64(rows) ? state.total - UInt64(rows) + 1 : 1)...max(1, state.total)
        case .around(let seq, let before, let after):
            return (seq > UInt64(before) ? seq - UInt64(before) : 1)...(seq + UInt64(after))
        }
    }

    private var visibleRows: Range<Int> {
        let rows = tableView.rows(in: scrollView.contentView.bounds)
        return (rows.location..<NSMaxRange(rows)).clamped(to: window.rows.indices)
    }

    /// The rows around `seq`: all that are visible, `span` more than the
    /// window has where it ends too soon (`up`, `down`), and elsewhere what
    /// is enough of it.
    private func requestAround(_ seq: UInt64, up: Bool = false, down: Bool = false) {
        guard let first = window.rows.first?.seq, let last = window.rows.last?.seq, !visibleRows.isEmpty else {
            return send(.around(seq: seq, before: Self.span, after: Self.span))
        }
        let span = UInt64(Self.span)
        let from = up ? (first > span ? first - span : 1) : firstNeeded
        let to = down ? last + span : lastNeeded
        send(.around(
            seq: seq, before: UInt32(clamping: max(span, seq > from ? seq - from : 0)),
            after: UInt32(clamping: max(span, to > seq ? to - seq : 0))))
    }

    /// The last row that has `margin` points and `edgeRows` rows between it
    /// and the viewport's top, or the window's first.
    private var firstNeeded: UInt64 {
        let top = scrollView.contentView.bounds.minY - 2 * margin
        guard top > 0 else { return window.rows.first?.seq ?? 1 }
        let row = min(tableView.row(at: NSPoint(x: 0, y: top)), visibleRows.lowerBound - 2 * Self.edgeRows)
        return window.rows.indices.contains(row) ? window.rows[row].seq : window.rows.first?.seq ?? 1
    }

    /// The same below the viewport.
    private var lastNeeded: UInt64 {
        let bottom = scrollView.contentView.bounds.maxY + 2 * margin
        let found = tableView.row(at: NSPoint(x: 0, y: bottom))
        guard found >= 0 else { return window.rows.last?.seq ?? 1 }
        let row = max(found, visibleRows.upperBound + 2 * Self.edgeRows)
        return window.rows.indices.contains(row) ? window.rows[row].seq : window.rows.last?.seq ?? 1
    }

    /// Follows the end with the rows on screen, however many of those at
    /// the end take no room: a smaller window would pull them away.
    private func requestTail() {
        guard window.reachesEnd, !window.rows.isEmpty, let last = window.rows.last?.seq else {
            return send(.tail(rows: Self.tailRows))
        }
        send(.tail(rows: max(Self.tailRows, UInt32(clamping: last + 1 - min(last, firstNeeded)))))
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
    var contentHeight: CGFloat {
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

    /// Changes the rows in one step. A table animates new row heights unless
    /// told otherwise, and rows it was still moving stayed where they were
    /// when the next change came.
    private func adjust(_ body: () -> Void) {
        adjusting += 1
        NSAnimationContext.beginGrouping()
        NSAnimationContext.current.duration = 0
        body()
        NSAnimationContext.endGrouping()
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
        if isFooter(row), let footer {
            let cell = NSTableCellView()
            footer.frame = cell.bounds
            footer.autoresizingMask = [.width, .height]
            cell.addSubview(footer)
            return cell
        }
        let view = tableView.makeView(withIdentifier: TranscriptRowView.identifier, owner: nil)
            as? TranscriptRowView ?? TranscriptRowView()
        if let answer = revealAnswer(ofRow: row) {
            show(answer, in: view)
            return view
        }
        var layout = layout(ofRow: row)
        if row < window.rows.count, let panel = placements[window.rows[row].seq]?.panel {
            layout.panelView = panelView(panel)
        }
        view.show(layout)
        return view
    }
}

/// A panel's view. It moves from row to row as the work goes on; one that
/// was off screen in between would play what it missed when it comes back.
private final class PanelHost: NSHostingView<TurnPanel> {
    private var left: TimeInterval?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        left = window == nil ? ProcessInfo.processInfo.systemUptime : nil
    }

    /// Longer than a move to another row takes.
    var wasAway: Bool { left.map { ProcessInfo.processInfo.systemUptime - $0 > 0.1 } ?? false }
}
