import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// The transcript with a stand-in for the core that answers its window
/// requests, as late as a test wants.
@MainActor
private final class WheelChat {
    let h: TranscriptHarness
    var rows: [TranscriptRow]
    private var held: Range<Int>
    private var asked: WindowRequest = .tail(rows: TranscriptListController.tailRows)
    private var answered = 0

    init(_ rows: [TranscriptRow], motion: TranscriptMotion = .instant) {
        self.rows = rows
        held = max(0, rows.count - Int(TranscriptListController.tailRows))..<rows.count
        h = TranscriptHarness(width: 700, height: 700, motion: motion)
        h.controller.usesDisplayLink = false
        h.controller.bottomInset = 140
        h.apply([.reset(
            rows: Array(rows[held]), total: UInt64(rows.count), newer: 0, live: TranscriptLive(state: .running),
            streaming: nil)])
        answer()
    }

    /// Sends the window asked for last, until nothing more is asked. No
    /// answer moves what is on screen.
    func answer(_ what: String = "", line: UInt = #line) {
        while answered < h.requests.count {
            answered = h.requests.count
            asked = h.requests[answered - 1]
            // A chat that opens with little but calls in a panel doesn't
            // fill the view yet, and its text moves down as it does.
            let isFilled = h.controller.contentHeight > h.viewport.height
            let shown = isFilled ? visible() : nil
            send()
            guard let shown else { continue }
            XCTAssertEqual(
                h.position(of: shown.seq) ?? .nan, shown.y, accuracy: 0.6, "\(asked) moved the chat \(what)", line: line)
        }
    }

    func add(_ new: [TranscriptRow]) {
        rows += new
        send()
    }

    private func send() {
        let count = rows.count
        let new: Range<Int> = switch asked {
        case .tail(let rows): max(0, count - Int(rows))..<count
        case .around(let seq, let before, let after):
            max(0, Int(seq) - 1 - Int(before))..<min(count, Int(seq) + Int(after))
        }
        let old = held
        held = new
        let newer = UInt64(count - new.upperBound)
        guard new.overlaps(old) else {
            return h.apply([.reset(
                rows: Array(rows[new]), total: UInt64(count), newer: newer, live: h.controller.state.live, streaming: nil)])
        }
        var patches: [TranscriptPatch] = []
        if new.lowerBound > old.lowerBound { patches.append(.trimFront(count: UInt32(new.lowerBound - old.lowerBound))) }
        if new.upperBound < old.upperBound { patches.append(.trimBack(count: UInt32(old.upperBound - new.upperBound))) }
        if new.lowerBound < old.lowerBound { patches.append(.prepend(rows: Array(rows[new.lowerBound..<old.lowerBound]))) }
        if new.upperBound > old.upperBound { patches.append(.append(rows: Array(rows[old.upperBound..<new.upperBound]))) }
        h.apply(patches + [.counts(total: UInt64(count), newer: newer)])
    }

    /// One event of a wheel (`lines`) or a trackpad (`points`), up positive.
    func wheel(lines: Int32 = 0, points: Int32 = 0, phase: Int64 = 0, momentum: Int64 = 0) {
        let event = CGEvent(
            scrollWheelEvent2Source: nil, units: points == 0 && lines != 0 ? .line : .pixel, wheelCount: 1,
            wheel1: lines + points, wheel2: 0, wheel3: 0)!
        // A ⇧ held on this Mac would turn it sideways.
        event.flags = []
        event.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
        event.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
        h.controller.scrollView.scrollWheel(with: NSEvent(cgEvent: event)!)
        h.layout()
    }

    /// Below the last row, above the composer.
    var toEnd: CGFloat { h.table.rect(ofRow: h.table.numberOfRows - 1).maxY + 140 - h.viewport.maxY }
    /// The first row on screen that has a height.
    func place() -> (seq: UInt64, y: CGFloat) { visible()! }

    private func visible() -> (seq: UInt64, y: CGFloat)? {
        let rows = h.table.rows(in: h.viewport)
        guard let index = (rows.location..<NSMaxRange(rows)).first(where: { h.table.rect(ofRow: $0).height > 1 })
        else { return nil }
        let seq = h.controller.window.rows[index].seq
        return (seq, h.position(of: seq)!)
    }
}

/// Findings 9 and 11: every wheel step moves the chat by the same distance,
/// and at the end it stays there.
@MainActor
final class TranscriptWheelTests: XCTestCase {
    private func hidden(_ seq: UInt64) -> TranscriptRow {
        var row = tool(seq, outputLines: 2)
        row.grouped = true
        return row
    }

    /// Turns whose calls are in their panel: hundreds of rows without
    /// height between a few that have one.
    private func turns(_ count: UInt64, hidden calls: UInt64) -> [TranscriptRow] {
        (1...count).map { seq in
            seq % (calls + 8) >= 8 ? hidden(seq) : message(seq, lines: seq % 11 == 0 ? 30 : Int(seq % 3) + 1)
        }
    }

    /// Up through old rows and back down, with the core's answers `late`
    /// events behind.
    private func checkSteps(_ rows: [TranscriptRow], late: Int, step: CGFloat, _ wheel: (WheelChat, Int32, Int) -> Void) {
        let chat = WheelChat(rows)
        for direction: Int32 in [1, -1] {
            for event in 0..<220 {
                let before = chat.place()
                let room = direction > 0
                    ? (chat.h.controller.window.rows.first!.seq == 1 ? chat.h.viewport.minY : .infinity)
                    : (chat.h.controller.window.reachesEnd ? chat.toEnd : .infinity)
                wheel(chat, direction, event)
                let wanted = min(step, room)
                XCTAssertEqual(
                    chat.h.position(of: before.seq)! - before.y, CGFloat(direction) * wanted, accuracy: 0.6,
                    "event \(event), direction \(direction), late \(late)")
                guard event % late == 0 else { continue }
                chat.answer("after event \(event), direction \(direction)")
            }
            chat.answer()
        }
        XCTAssertTrue(chat.h.controller.state.isFollowing)
        XCTAssertEqual(chat.toEnd, 0, accuracy: 0.6)
    }

    func testEveryWheelStepIsTheSameInAFinishedChat() {
        for late in [1, 5] {
            checkSteps(turns(1_500, hidden: 0), late: late, step: 72) { chat, up, _ in chat.wheel(lines: 3 * up) }
        }
    }

    func testEveryWheelStepIsTheSameThroughLongTurns() {
        for calls: UInt64 in [60, 700] {
            checkSteps(turns(3_000, hidden: calls), late: 2, step: 72) { chat, up, _ in chat.wheel(lines: 3 * up) }
        }
    }

    /// A trackpad's drag and its momentum, which goes on past the end.
    func testATrackpadMovesByItsDeltasAndStopsAtTheEnd() {
        checkSteps(turns(1_500, hidden: 100), late: 3, step: 40) { chat, up, event in
            if event < 110 {
                chat.wheel(points: 40 * up, phase: event == 0 ? 1 : 2)
            } else {
                chat.wheel(points: 40 * up, momentum: event == 110 ? 1 : 2)
            }
        }
    }

    /// Finding 9: the end of a turn with more hidden calls than the window
    /// keeps at the end.
    func testReachingTheEndOfALongTurnMovesNothing() {
        let rows = turns(400, hidden: 0) + (401...900).map { self.hidden($0) } + [message(901, lines: 2)]
        let chat = WheelChat(rows)
        for _ in 0..<12 { chat.wheel(lines: 3); chat.answer() }
        XCTAssertFalse(chat.h.controller.state.isFollowing)
        for _ in 0..<12 { chat.wheel(lines: -3) }
        XCTAssertTrue(chat.h.controller.state.isFollowing)
        XCTAssertEqual(chat.toEnd, 0, accuracy: 0.6)
        let shown = chat.place()
        chat.answer()
        XCTAssertEqual(chat.h.position(of: shown.seq) ?? .nan, shown.y, accuracy: 0.6)
        for _ in 0..<5 {
            chat.wheel(lines: -3)
            chat.answer()
            XCTAssertEqual(chat.h.position(of: shown.seq) ?? .nan, shown.y, accuracy: 0.6)
        }
    }

    /// The same while the turn works: its calls push rows out of the
    /// window, but not off the screen.
    func testCallsThatShowNoRowMoveNothingAtTheEnd() {
        let chat = WheelChat(turns(300, hidden: 0))
        let shown = chat.place()
        for seq in UInt64(301)...800 {
            chat.add([hidden(seq)])
            XCTAssertEqual(chat.h.position(of: shown.seq) ?? .nan, shown.y, accuracy: 0.6, "call \(seq)")
            // The core answers a few calls later.
            if seq % 5 == 0 { chat.answer() }
        }
        XCTAssertTrue(chat.h.controller.state.isFollowing)
    }

    /// Scrolling to the end while an answer streams in and glides.
    func testReachingTheEndWhileAnAnswerStreamsStaysThere() {
        let chat = WheelChat(turns(600, hidden: 0), motion: .animated)
        for _ in 0..<10 { chat.wheel(lines: 3) }
        chat.answer()
        let stream = MarkdownStream()
        var text = ""
        for step in 0..<160 {
            text += "word\(step) and more. " + (step % 9 == 0 ? "\n\n" : "")
            chat.h.apply([.stream(change: stream.update(text: text))])
            chat.h.controller.tick(1.0 / 60)
            chat.wheel(points: -30, phase: step < 80 ? 2 : 0, momentum: step < 80 ? 0 : 2)
            chat.answer()
            if step > 100 {
                XCTAssertTrue(chat.h.controller.state.isFollowing, "step \(step)")
                XCTAssertEqual(chat.toEnd, 0, accuracy: 0.6, "step \(step)")
            }
        }
    }

    /// Reading back during a turn: only the wheel moves the text.
    func testWheelStepsAreTheSameWhileATurnRuns() {
        let chat = WheelChat(turns(900, hidden: 0))
        let stream = MarkdownStream()
        var text = ""
        for step in 0..<120 {
            let before = chat.place()
            chat.wheel(lines: step < 80 ? 2 : -1)
            text += "word\(step) "
            chat.h.apply([.stream(change: stream.update(text: text))])
            if step % 10 == 5 {
                chat.add([hidden(UInt64(chat.rows.count) + 1)])
            }
            chat.answer()
            XCTAssertEqual(
                chat.h.position(of: before.seq)! - before.y, step < 80 ? 48 : -24, accuracy: 0.6, "step \(step)")
        }
    }
}
