import AitvarasCore
import AitvarasTokens
import Foundation
import Observation
import SwiftUI

/// One turn's activity panel: what the core says about the turn, and which
/// of its calls shows on the stage now. The panel runs behind the agent
/// calmly: calls that come faster than views open are shown as one batch
/// (activity-panel.md, "Faster than the animation").
@MainActor
@Observable
final class TurnPanelModel {
    /// A tool's bubble in the tool bar.
    struct Bubble: Identifiable, Equatable {
        let id: UInt64
        let symbol: String
        let label: String
        /// On the terminal's ground, as its live view was.
        var dark = false
        var count = 1
        var failed = false
        /// When it came, unless it was there from the start.
        var arrived: TimeInterval?
    }

    /// What the stage shows: one call, or several as a batch.
    struct Live: Equatable {
        var calls: [ActivityEntry]
        let opened: TimeInterval
        /// When it came, unless it was there from the start.
        var arrived: TimeInterval?
        var id: UInt64 { calls.first?.seq ?? 0 }
        var dark: Bool { calls.allSatisfy { $0.kind == .terminal } }
    }

    /// A live view on its way into its bubble.
    struct Landing: Identifiable, Equatable {
        let id: UInt64
        let dark: Bool
        /// The bubble it lands in; another ground only for a mixed batch.
        let ontoDark: Bool
    }

    private(set) var activity: TurnActivity
    private(set) var isOpen: Bool
    /// The turn's rows show above the panel (activity-panel.md, "Details").
    var detailsOpen = false
    private(set) var bubbles: [Bubble] = []
    private(set) var live: Live?
    private(set) var landing: Landing?
    /// Since when no call runs.
    private(set) var idleSince: Date

    /// The panel's height changed.
    @ObservationIgnored var resized: () -> Void = {}
    /// Shows or hides the details; the list has the rows.
    @ObservationIgnored var toggleDetails: () -> Void = {}
    /// Ends the silent turn and goes on; `nil` where the chat is a copy.
    @ObservationIgnored var stopAndContinue: (@MainActor () async -> Void)?
    let stopping = OneAtATime()
    /// A review of what the chat changed can start from this box: the last answer's.
    var reviewOffer: ReviewOffer?
    @ObservationIgnored var startReview: (@MainActor () async -> Void)?
    let reviewing = OneAtATime()
    /// The finished summary's height, by width.
    @ObservationIgnored private var summaryHeight: (width: CGFloat, height: CGFloat)?
    /// Fixed in tests and pictures.
    @ObservationIgnored let clock: () -> Date
    @ObservationIgnored private let automatic: Bool
    @ObservationIgnored private var seen: Set<UInt64> = []
    /// The bubble of each call that has landed.
    @ObservationIgnored private var bubbleOf: [UInt64: UInt64] = [:]
    /// Calls not shown yet, with when they arrived.
    @ObservationIgnored private var waiting: [(entry: ActivityEntry, arrived: TimeInterval)] = []
    @ObservationIgnored private var runner: Task<Void, Never>?
    @ObservationIgnored private let memory: PanelMemory

    /// `automatic` off: tests call `step` themselves.
    init(
        _ activity: TurnActivity, memory: PanelMemory = PanelMemory(), clock: @escaping () -> Date = Date.init,
        automatic: Bool = true
    ) {
        self.activity = activity
        self.memory = memory
        self.clock = clock
        self.automatic = automatic
        let kept = memory.panel(of: activity)
        // The record of an earlier run starts as its pill.
        isOpen = activity.panel && activity.phase.isActive && kept?.isOpen != false
        // Calls that ran or came since then ended at a time nobody told.
        idleSince = kept.flatMap { $0.calls == activity.calls ? $0.idleSince : nil } ?? clock()
        let calls = activity.entries.filter { $0.kind != .narration }
        seen = Set(calls.map(\.seq))
        for call in calls {
            if activity.phase.isActive, call.state == .running {
                live = Live(calls: (live?.calls ?? []) + [call], opened: now)
            } else {
                add([call], arrived: nil)
            }
        }
        remember()
        run()
    }

    private func remember() {
        // A turn too small for a panel was never closed by the user.
        // A call that waited for approval has landed and still runs.
        let idle = live == nil && waiting.isEmpty
            && !activity.entries.contains { $0.state == .running || $0.state == .waitingForApproval }
        memory.keep(
            .init(isOpen: isOpen || !activity.panel, idleSince: idle ? idleSince : nil, calls: activity.calls),
            of: activity)
    }

    private var now: TimeInterval { clock().timeIntervalSinceReferenceDate }

    // MARK: From the core

    func update(_ next: TurnActivity) {
        let before = activity.phase.isActive ? height : nil
        let wasPanel = activity.panel
        let held = Set(activity.entries.filter { $0.state == .waitingForApproval && bubbleOf[$0.seq] != nil }.map(\.seq))
        activity = next
        summaryHeight = nil
        if next.panel, !wasPanel, next.phase.isActive { isOpen = true }
        let byRow = Dictionary(next.entries.map { ($0.seq, $0) }, uniquingKeysWith: { $1 })
        for entry in next.entries where entry.kind != .narration && !seen.contains(entry.seq) {
            seen.insert(entry.seq)
            waiting.append((entry, now))
        }
        // One the user allowed after its view had landed gets a view again.
        for entry in next.entries where held.contains(entry.seq) && live?.calls.contains(where: { $0.seq == entry.seq }) != true {
            if entry.state == .running {
                waiting.append((entry, now))
            } else if entry.state != .waitingForApproval {
                idleSince = clock()
            }
        }
        waiting = waiting.map { (byRow[$0.entry.seq] ?? $0.entry, $0.arrived) }
        if var shown = live {
            shown.calls = shown.calls.map { byRow[$0.seq] ?? $0 }
            live = shown
        }
        markFailed(next.entries)
        if !next.phase.isActive { finish() }
        remember()
        run()
        if !next.phase.isActive || height != before { resized() }
    }

    func toggle() {
        guard activity.panel, activity.phase.isActive else { return }
        isOpen.toggle()
        remember()
        resized()
    }

    // MARK: The stage

    private func run() {
        guard automatic, runner == nil, live != nil || !waiting.isEmpty else { return }
        runner = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(100))
                guard let self, self.step() else { break }
            }
            self?.runner = nil
        }
    }

    /// Moves the stage on. Returns whether there is more to come.
    @discardableResult
    func step() -> Bool {
        let time = now
        if let live {
            let done = !live.calls.contains { $0.state == .running }
            if done, time - live.opened >= AitvarasTokens.Duration.liveMinDwell { land(live) }
        } else if let first = waiting.first {
            let age = time - first.arrived
            if waiting.count > 1 {
                open(waiting.map(\.entry), at: time)
            } else if age >= AitvarasTokens.Duration.iconOnlyBelow {
                if first.entry.state != .running, first.entry.detail.isEmpty {
                    // Over already, and nothing to see.
                    add([first.entry], arrived: time)
                    waiting = []
                    idleSince = clock()
                    remember()
                } else {
                    open([first.entry], at: time)
                }
            }
        }
        return live != nil || !waiting.isEmpty
    }

    private func open(_ calls: [ActivityEntry], at time: TimeInterval) {
        live = Live(calls: calls, opened: time, arrived: time)
        waiting = []
    }

    private func land(_ shown: Live) {
        live = nil
        add(shown.calls, arrived: now)
        idleSince = clock()
        remember()
        guard isOpen, automatic, Motion.allowsMovement else { return }
        let home = bubbles.first { $0.id == bubbleOf[shown.id] }
        let flight = Landing(id: home?.id ?? shown.id, dark: shown.dark, ontoDark: home?.dark ?? shown.dark)
        landing = flight
        Task { [weak self] in
            let last = AitvarasMotion.Activity.LiveToToolbar.liveOpacity
            try? await Task.sleep(for: .seconds(last.delay + AitvarasTokens.Duration.fast))
            if self?.landing == flight { self?.landing = nil }
        }
    }

    /// The turn is over: whatever was still to come only lands.
    private func finish() {
        add((live?.calls ?? []) + waiting.map(\.entry), arrived: now)
        live = nil
        waiting = []
    }

    /// One bubble per tool of a batch, with its count.
    private func add(_ calls: [ActivityEntry], arrived: TimeInterval?) {
        var added: [Bubble] = []
        markFailed(calls)
        // One that waited for approval has its bubble already.
        for call in calls where bubbleOf[call.seq] == nil {
            let symbol = call.symbol
            if let index = added.firstIndex(where: { $0.symbol == symbol }) {
                bubbleOf[call.seq] = added[index].id
                added[index].count += 1
                added[index].failed = added[index].failed || call.state?.isBad == true
            } else {
                bubbleOf[call.seq] = call.seq
                added.append(Bubble(
                    id: call.seq, symbol: symbol, label: call.title, dark: call.kind == .terminal,
                    failed: call.state?.isBad == true, arrived: arrived))
            }
        }
        bubbles += added
    }

    private func markFailed(_ calls: [ActivityEntry]) {
        let bad = Set(calls.filter { $0.state?.isBad == true }.compactMap { bubbleOf[$0.seq] })
        for index in bubbles.indices where bad.contains(bubbles[index].id) && !bubbles[index].failed {
            bubbles[index].failed = true
        }
    }

    /// Whether something that arrived then still animates in. What came
    /// while nobody looked at the panel is simply there (activity-panel.md,
    /// "Once, and only while it is watched").
    func isNew(_ arrived: TimeInterval?) -> Bool {
        arrived.map { now - $0 < Self.newFor } ?? false
    }

    private static let newFor: TimeInterval = 0.5

    // MARK: What it says

    /// Why the running turn doesn't get on (chat.md, "Is it really working?").
    var stuck: TurnStuck? { activity.phase == .working ? activity.stuck : nil }

    /// Only silence needs the user: the rest the CLI retries itself.
    var offersStop: Bool { stuck?.kind == .silent && stopAndContinue != nil }

    var dot: DotState { stuck == nil ? activity.phase.dot : .stuck }

    /// "No sign of life for 2:14" counts, so it needs the time.
    func title(at date: Date) -> String {
        guard let stuck else { return title }
        return stuck.note ?? "No sign of life for \(Self.minutes(date.timeIntervalSince1970 - Double(stuck.sinceMs) / 1000))"
    }

    /// The call that runs now and for how long, once that is worth telling.
    func runningCall(at date: Date) -> (title: String, time: String)? {
        guard activity.phase == .working,
            let call = activity.entries.last(where: { $0.kind != .narration && $0.state == .running }),
            let time = runningTime(of: call, at: date)
        else { return nil }
        return (call.title, time)
    }

    func runningTime(of call: ActivityEntry, at date: Date) -> String? {
        guard call.state == .running, let started = activity.startedMs, let at = call.at else { return nil }
        let seconds = date.timeIntervalSince1970 - Double(started) / 1000 - Double(at)
        return seconds < Self.longCall ? nil : Self.minutes(seconds)
    }

    /// Seconds until a call shows how long it runs.
    static let longCall = 10.0

    private var title: String {
        switch activity.phase {
        case .working: "Working"
        case .waiting: "Waiting for you"
        case .finished: saysMore ? "In short" : "Finished"
        case .stopped: "Stopped"
        case .failed: "Failed"
        }
    }

    /// The newest sentence, or the agent's words in the box.
    var narration: String? { activity.narration }

    /// The box has more than its head.
    var saysMore: Bool { narration != nil || !TurnSummary.facts(activity).isEmpty }

    /// The last calls, oldest first, for the stage while the model tells
    /// nothing of its thinking.
    var recentCalls: [ActivityEntry] {
        activity.entries.filter { $0.kind != .narration && $0.state != .running }.suffix(4)
    }

    var doneSteps: Int { activity.steps.filter { $0.state == .done }.count }

    /// "2 of 5  1:04"
    func meta(at date: Date) -> String {
        var parts: [String] = []
        if !activity.steps.isEmpty { parts.append("\(doneSteps) of \(activity.steps.count)") }
        if stuck == nil, let elapsed = elapsed(at: date) { parts.append(elapsed) }
        return parts.joined(separator: "  ")
    }

    /// The time the agent worked; `nil` when it isn't known.
    func elapsed(at date: Date) -> String? {
        guard let started = activity.startedMs else { return nil }
        let end = activity.stoppedMs.map { Double($0) } ?? date.timeIntervalSince1970 * 1000
        return Self.minutes((end - Double(started) - Double(activity.waitedMs)) / 1000)
    }

    static func minutes(_ seconds: Double) -> String {
        let whole = Int(max(0, seconds))
        return "\(whole / 60):\(String(format: "%02d", whole % 60))"
    }

    // MARK: Size

    static let pillHeight = AitvarasTokens.Control.heightLg
    static let headHeight: CGFloat = 40
    static let progressHeight: CGFloat = 9
    static let stepHeight: CGFloat = 24
    static let maxSteps = 6
    static let toolBarHeight: CGFloat = 52
    static let stageHeight: CGFloat = 148
    static let narrationHeight: CGFloat = 54

    var stepsHeight: CGFloat {
        let count = activity.steps.count
        return count == 0 ? 0 : CGFloat(min(count, Self.maxSteps)) * Self.stepHeight + 6
    }

    /// One size for the whole run: only the plan's arrival changes it.
    var panelHeight: CGFloat {
        Self.headHeight + (activity.steps.isEmpty ? 0 : Self.progressHeight + stepsHeight)
            + Self.toolBarHeight + Self.stageHeight + Self.narrationHeight
    }

    /// While the turn runs.
    var height: CGFloat { isOpen ? panelHeight : Self.pillHeight }

    /// In a column of `width`: a finished turn's summary is as high as what
    /// it says.
    func height(width: CGFloat) -> CGFloat {
        guard !activity.phase.isActive else { return height }
        if let summaryHeight, summaryHeight.width == width { return summaryHeight.height }
        let host = NSHostingController(rootView: TurnSummary(model: self).frame(width: width))
        let height = ceil(host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height)
        summaryHeight = (width, height)
        return height
    }

    /// The room its view gets: an open panel's also while it closes, since
    /// only the shape inside shrinks.
    func viewHeight(width: CGFloat) -> CGFloat {
        activity.phase.isActive ? panelHeight : height(width: width)
    }

    /// Whether there is anything to list.
    var hasDetails: Bool { activity.hasDetails }
    /// Where the tool bar starts.
    var toolBarTop: CGFloat {
        Self.headHeight + (activity.steps.isEmpty ? 0 : Self.progressHeight + stepsHeight)
    }
}

/// How one chat's running turn shows its panel, kept while the chat isn't
/// on screen.
@MainActor
final class PanelMemory {
    struct Panel: Equatable {
        var isOpen: Bool
        /// `nil` while a call ran.
        var idleSince: Date?
        /// The turn's calls by then.
        var calls: UInt32
    }

    private var kept: (turn: UInt64, panel: Panel)?

    /// A row number alone could be another turn's after a rewind.
    private static func id(_ turn: TurnActivity) -> UInt64 { turn.startedMs ?? turn.first }

    func panel(of turn: TurnActivity) -> Panel? {
        guard turn.phase.isActive, let kept, kept.turn == Self.id(turn) else { return nil }
        return kept.panel
    }

    /// Only while the turn runs. Earlier turns say nothing about it.
    func keep(_ panel: Panel, of turn: TurnActivity) {
        if turn.phase.isActive {
            kept = (Self.id(turn), panel)
        } else if kept?.turn == Self.id(turn) {
            kept = nil
        }
    }
}

extension TurnPhase {
    var isActive: Bool { self == .working || self == .waiting }
}

extension ToolRowState {
    var isBad: Bool { self == .failed || self == .denied }
}

@MainActor
extension ActivityEntry {
    var symbol: String {
        switch kind {
        case .narration: "text.alignleft"
        case .terminal: "terminal"
        case .read: "doc.text"
        case .search: "magnifyingglass"
        case .edit: "pencil"
        case .web: "globe"
        case .other: TranscriptLayouts.symbol(tool: name)
        }
    }

    /// "Searched the web", "Terminal", "Read".
    var plainName: String { label ?? (kind == .terminal ? "Terminal" : RequestContent.plainName(name)) }
    var title: String { text.isEmpty || text == name ? plainName : "\(plainName): \(text)" }

    /// What came of it, in a few words.
    var outcome: String? {
        switch state {
        case .failed: "failed"
        case .denied: "denied"
        case .notRun: "not run"
        case .waitingForApproval: "waiting for you"
        default: result
        }
    }
}
