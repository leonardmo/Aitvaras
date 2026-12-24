import AitvarasCore
import AitvarasTokens
import AppKit
import Observation

/// How a transcript shows streaming text.
public enum TranscriptMotion: Sendable {
    /// Text shows as it arrives (tests, and anything measuring pixels).
    case instant
    /// Text flows in and fades (chat.md, "Streaming answers").
    case animated
}

/// The motion preference (design/motion/README.md, "Reduce Motion"): with
/// Reduce Motion on, movement (the list gliding with a growing answer) is
/// instant, while fades and the reveal still play. "Play animations even
/// with Reduce Motion" brings the movement back. A per-Mac display
/// preference like Reduce Motion itself, so it lives in this Mac's
/// defaults, not in the core.
@MainActor
public enum Motion {
    public static let alwaysAnimateKey = "appearance.alwaysAnimate"
    /// Replaced in tests.
    static var systemReducesMotion: () -> Bool = {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }
    static var defaults: UserDefaults = .standard

    public static var alwaysAnimate: Bool {
        get { defaults.bool(forKey: alwaysAnimateKey) }
        set {
            defaults.set(newValue, forKey: alwaysAnimateKey)
            MotionChanges.shared.bump()
        }
    }

    /// Whether things may move, not only fade. Views that read it in their
    /// body redraw when Reduce Motion or Always animate changes (X1).
    static var allowsMovement: Bool {
        MotionChanges.shared.read()
        return !systemReducesMotion() || alwaysAnimate
    }
}

/// Counts changes to what decides `Motion.allowsMovement`, so SwiftUI
/// views that read it observe them. Written on the main thread only.
@Observable
final class MotionChanges: @unchecked Sendable {
    static let shared = MotionChanges()
    private var count = 0
    @ObservationIgnored private var observer: NSObjectProtocol?

    private init() {
        observer = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in self?.bump() }
    }

    func read() { _ = count }
    func bump() { count += 1 }
}

/// A row whose content is revealed: the streaming row, or a stored answer
/// whose reveal is finishing.
enum RevealRow: Hashable {
    case streaming
    case row(UInt64)
}

extension TranscriptListController {
    /// Time constant of a growing row's height, in seconds.
    static let easeTime = 0.09
    /// Slowest a growing row's height moves, in points per second.
    static let easeSpeed = 600.0

    /// Brings the streaming answer up to date with the window after a
    /// batch. Returns whether the streaming row's content changed.
    func updateAnswer(_ change: TranscriptWindow.Change) -> Bool {
        var changed = false
        if let stream = window.stream {
            if change.streamStarted || answer == nil {
                startAnswer()
                answer?.replace(stream.committed + stream.tail)
                changed = true
            } else if change.reset {
                answer?.replace(stream.committed + stream.tail)
                changed = true
            } else if change.streamChanged, let answer {
                let known = min(answerCommitted, stream.committed.count)
                answer.grow(
                    committed: known, added: Array(stream.committed[known...]), tail: stream.tail)
                changed = true
            }
            answerCommitted = stream.committed.count
        } else if let answer {
            handOver(answer, appended: change.appended)
            endAnswer()
            changed = true
        }
        if change.reset, let revealing, window.index(of: revealing.seq) == nil {
            endReveal()
        }
        if motion == .instant {
            answer?.reveal.showAll()
        }
        startFramesIfNeeded()
        return changed
    }

    /// The text was stored: its row finishes the reveal where the stream
    /// left off, within `StreamReveal.finishTime`.
    private func handOver(_ streamed: StreamingAnswer, appended: Int) {
        guard motion == .animated, !streamed.reveal.isDone else { return }
        for row in window.rows.suffix(appended) {
            guard !row.grouped, case .assistant(let answer, let commentary) = row.item else { continue }
            let text = AitvarasTokens.Color.Text.self
            let finishing = StreamingAnswer(color: commentary ? text.secondary : text.primary)
            finishing.reveal = streamed.reveal
            finishing.replace(answer.blocks)
            finishing.reveal.finish()
            endReveal()
            setRevealing((row.seq, finishing))
            setShownHeight(shownHeight(.streaming), for: .row(row.seq))
            return
        }
    }

    func revealRow(ofRow row: Int) -> RevealRow? {
        if row >= window.rows.count {
            // Not the cards below it.
            guard row == window.rows.count else { return nil }
            return window.streaming != nil && answer != nil ? .streaming : nil
        }
        if let revealing, window.rows[row].seq == revealing.seq {
            return .row(revealing.seq)
        }
        return nil
    }

    func revealAnswer(ofRow row: Int) -> StreamingAnswer? {
        switch revealRow(ofRow: row) {
        case .streaming: answer
        case .row: revealing?.answer
        case nil: nil
        }
    }

    private func answer(for key: RevealRow) -> StreamingAnswer? {
        switch key {
        case .streaming: answer
        case .row(let seq): revealing?.seq == seq ? revealing?.answer : nil
        }
    }

    private func index(of key: RevealRow) -> Int? {
        switch key {
        case .streaming: window.streaming != nil && answer != nil ? window.rows.count : nil
        case .row(let seq): window.index(of: seq)
        }
    }

    func show(_ answer: StreamingAnswer, in view: TranscriptRowView) {
        let (layout, keys, shown) = answer.layout()
        view.show(
            layout, keys: keys,
            heights: answer.heights(of: shown, width: max(1, scrollView.contentView.bounds.width)))
    }

    /// Redraws a revealed row in place, keeping its finished blocks' views.
    func refresh(_ key: RevealRow) {
        guard let index = index(of: key), let answer = answer(for: key) else { return }
        tableView.noteHeightOfRows(withIndexesChanged: [index])
        if let view = tableView.view(atColumn: 0, row: index, makeIfNecessary: false) as? TranscriptRowView {
            show(answer, in: view)
        }
    }

    /// One frame: reveals move on, growing rows ease toward their height,
    /// and the list keeps the scroll rule.
    func tick(_ seconds: Double) {
        let anchor = state.isFollowing ? nil : captureAnchorForReveal()
        var keys: [RevealRow] = [.streaming]
        if let revealing { keys.append(.row(revealing.seq)) }
        let width = max(1, scrollView.contentView.bounds.width)
        adjustForReveal {
            for key in keys {
                guard let answer = answer(for: key), let row = index(of: key) else { continue }
                let before = answer.reveal.frontier
                answer.reveal.advance(by: seconds)
                let target = answer.height(width: width)
                // Eases from the height the row has now.
                var shown = shownHeight(key) ?? tableView.rect(ofRow: row).height
                if Motion.allowsMovement {
                    // Exponential, but never slower than `easeSpeed`, so
                    // the last points don't trail the text.
                    let gap = target - shown
                    let step = max(abs(gap) * (1 - exp(-seconds / Self.easeTime)), Self.easeSpeed * seconds)
                    shown += min(abs(gap), step) * (gap < 0 ? -1 : 1)
                    if abs(target - shown) < 0.5 { shown = target }
                } else {
                    shown = target
                }
                let eased = shownHeight(key)
                setShownHeight(shown == target ? nil : shown, for: key)
                if answer.reveal.frontier != before || eased != shownHeight(key) {
                    refresh(key)
                }
            }
            if let revealing, revealing.answer.reveal.isDone, shownHeight(.row(revealing.seq)) == nil {
                // Finished: the row is an ordinary row again.
                let seq = revealing.seq
                endReveal()
                forgetHeight(seq)
                if let index = window.index(of: seq) {
                    tableView.noteHeightOfRows(withIndexesChanged: [index])
                    tableView.reloadData(forRowIndexes: [index], columnIndexes: [0])
                }
            }
            restoreAfterReveal(anchor)
        }
        tableView.showSelection()
        if !needsFrames { stopFrames() }
    }

    var needsFrames: Bool {
        guard motion == .animated else { return false }
        if let answer, !answer.reveal.isDone { return true }
        return revealing != nil || hasShownHeights
    }

    func startFramesIfNeeded() {
        guard needsFrames, !hasDisplayLink, usesDisplayLink else { return }
        startDisplayLink()
    }
}
