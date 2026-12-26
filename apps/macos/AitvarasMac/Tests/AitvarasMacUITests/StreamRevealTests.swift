import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Streaming answers flow in (chat.md, "Streaming answers"): the pace, the
/// fade, finishing, Reduce Motion and the scroll rule while rows grow.
@MainActor
final class StreamRevealTests: XCTestCase {
    private let frame = 1.0 / 60
    private let idle = TranscriptLive(state: .seen)
    private var savedReduce: (() -> Bool)!
    private var savedDefaults: UserDefaults!

    override func setUp() async throws {
        savedReduce = Motion.systemReducesMotion
        savedDefaults = Motion.defaults
        Motion.defaults = UserDefaults(suiteName: "stream-reveal-\(UUID().uuidString)")!
        Motion.systemReducesMotion = { false }
    }

    override func tearDown() async throws {
        Motion.systemReducesMotion = savedReduce
        Motion.defaults = savedDefaults
    }

    // MARK: Pace

    func testABurstIsSpreadOutAndCaughtUpQuickly() {
        var reveal = StreamReveal()
        reveal.available = 1_000
        reveal.advance(by: frame)
        XCTAssertLessThan(reveal.frontier, 200, "a burst doesn't appear at once")
        for _ in 0..<60 { reveal.advance(by: frame) } // one second
        XCTAssertGreaterThan(reveal.frontier, 990, "caught up within about a second")
    }

    func testASteadyStreamStaysAFewHundredMillisecondsBehind() {
        var reveal = StreamReveal()
        let rate = 400.0 // characters per second
        var arrived = 0.0
        var worst = 0.0
        for _ in 0..<(3 * 60) {
            arrived += rate * frame
            reveal.available = Int(arrived)
            reveal.advance(by: frame)
            worst = max(worst, arrived - reveal.frontier)
        }
        XCTAssertLessThan(worst / rate, 0.25, "behind by \(worst) characters")
    }

    func testTheEndOfABurstDoesNotCrawl() {
        var reveal = StreamReveal()
        reveal.available = 5
        var frames = 0
        while !reveal.isDone, frames < 600 {
            reveal.advance(by: frame)
            frames += 1
        }
        XCTAssertLessThan(Double(frames) * frame, 0.4)
    }

    func testFinishingShowsTheRestWithinItsTime() {
        var reveal = StreamReveal()
        reveal.available = 20_000
        reveal.advance(by: frame)
        reveal.finish()
        var elapsed = 0.0
        while !reveal.isDone {
            reveal.advance(by: frame)
            elapsed += frame
        }
        XCTAssertLessThanOrEqual(elapsed, StreamReveal.finishTime + frame)
    }

    // MARK: Text

    func testTheWordBeingWrittenIsLaidOutWholeAndFadesIn() {
        let text = NSAttributedString(
            string: "Hello wonderful world",
            attributes: [.foregroundColor: NSColor.black, .font: NSFont.systemFont(ofSize: 13)])
        let shown = StreamingAnswer.revealed(text, progress: 8)
        XCTAssertEqual(shown.string, "Hello wonderful", "the whole word, so it never jumps lines")
        func alpha(_ index: Int) -> CGFloat {
            (shown.attribute(.foregroundColor, at: index, effectiveRange: nil) as! NSColor).alphaComponent
        }
        XCTAssertEqual(alpha(14), 0, "not reached yet")
        let fading = StreamingAnswer.revealed(text, progress: 20)
        func faded(_ index: Int) -> CGFloat {
            (fading.attribute(.foregroundColor, at: index, effectiveRange: nil) as! NSColor).alphaComponent
        }
        XCTAssertGreaterThan(faded(0), faded(10), "older characters are more opaque")
        XCTAssertGreaterThan(faded(10), 0)
        XCTAssertEqual(faded(20), 0)
        let done = StreamingAnswer.revealed(text, progress: Double(text.length) + StreamReveal.fade)
        XCTAssertEqual(done.string, text.string)
        XCTAssertEqual((done.attribute(.foregroundColor, at: text.length - 1, effectiveRange: nil) as! NSColor).alphaComponent, 1)
    }

    func testCodeShowsLineByLine() {
        XCTAssertEqual(StreamingAnswer.lines("let a = 1\nlet b = 2\n", upTo: 3), "let a = 1")
        XCTAssertEqual(StreamingAnswer.lines("let a = 1\nlet b = 2", upTo: 12), "let a = 1\nlet b = 2")
    }

    // MARK: In the list

    private func harness() -> TranscriptHarness {
        let h = TranscriptHarness(motion: .animated)
        h.controller.usesDisplayLink = false
        h.apply([.reset(rows: messages(1...20), total: 20, newer: 0, live: idle, streaming: nil)])
        return h
    }

    private func run(_ h: TranscriptHarness, seconds: Double, check: () -> Void = {}) {
        var elapsed = 0.0
        while elapsed < seconds {
            h.controller.tick(frame)
            h.layout()
            check()
            elapsed += frame
        }
    }

    private var streamingIndex: Int { 20 }

    func testTextFlowsInAndTheStoredRowTakesOverWithoutAJump() {
        let h = harness()
        let stream = MarkdownStream()
        h.apply([.stream(change: stream.update(text: mixedAnswer))])
        let start = h.table.rect(ofRow: streamingIndex).height
        run(h, seconds: 0.1) { XCTAssertTrue(h.lastRowFullyVisible) }
        let early = h.table.rect(ofRow: streamingIndex).height
        XCTAssertGreaterThan(early, start, "text is flowing in")
        XCTAssertFalse(h.controller.answer!.reveal.isDone)

        // The message is stored while the reveal is behind: the row
        // finishes it, quickly, then is an ordinary row of the same height.
        h.apply([
            .append(rows: [TranscriptRow(seq: 21, item: .assistant(answer: parseMarkdown(text: mixedAnswer), commentary: false))]),
            .counts(total: 21, newer: 0),
            .stream(change: .end),
        ])
        XCTAssertEqual(h.controller.revealing?.seq, 21)
        run(h, seconds: StreamReveal.finishTime + 0.25) { XCTAssertTrue(h.lastRowFullyVisible) }
        XCTAssertNil(h.controller.revealing)
        let finished = h.table.rect(ofRow: 20).height
        let measured = TranscriptLayouts.layout(
            .assistant(answer: parseMarkdown(text: mixedAnswer), commentary: false),
            actions: TranscriptActions(), inputs: CardInputs()
        ).height(width: h.table.bounds.width)
        XCTAssertEqual(finished, measured, "the stored row has the finished stream's height")
        XCTAssertFalse(h.controller.needsFrames)
    }

    func testTheStoredRowShowsItsOwnBlocksInARecycledView() {
        let h = harness()
        let stream = MarkdownStream()
        h.apply([.stream(change: stream.update(text: "Alpha para.\n\nBravo"))])
        let full = "Alpha para.\n\nBravo para.\n\nCharlie.\n\n" + String(repeating: "Delta long text ", count: 60)
        h.apply([.stream(change: stream.update(text: full))])
        run(h, seconds: 0.2)
        h.apply([
            .append(rows: [answer(21, full)]), .counts(total: 21, newer: 0), .stream(change: .end),
        ])
        run(h, seconds: frame)
        let view = h.table.view(atColumn: 0, row: 20, makeIfNecessary: false)!
        let texts = view.subviews.compactMap { ($0 as? MarkdownPartView)?.subviews.compactMap { ($0 as? NSTextField)?.stringValue }.first }
        XCTAssertEqual(Array(texts.prefix(3)), ["Alpha para.", "Bravo para.", "Charlie."])
    }

    /// A covered window draws no frames: the first of two answers must not
    /// stay invisible when the second one comes.
    func testAnAnswerShowsWholeOnceTheNextOneAppears() {
        let h = harness()
        for seq in 21...22 as ClosedRange<UInt64> {
            h.apply([.stream(change: MarkdownStream().update(text: "goodbye"))])
            h.apply([
                .append(rows: [answer(seq, "goodbye")]), .counts(total: seq, newer: 0), .stream(change: .end),
            ])
            XCTAssertEqual(h.controller.revealing?.seq, seq)
        }
        h.layout()
        let view = h.table.view(atColumn: 0, row: 20, makeIfNecessary: false)!
        let text = view.subviews.compactMap { ($0 as? MarkdownPartView)?.subviews.compactMap { $0 as? NSTextField }.first }.first
        XCTAssertEqual(text?.stringValue, "goodbye")
        let color = text?.attributedStringValue.attribute(.foregroundColor, at: 6, effectiveRange: nil) as? NSColor
        XCTAssertGreaterThan(color?.usingColorSpace(.sRGB)?.alphaComponent ?? 1, 0.8)
        let measured = TranscriptLayouts.layout(
            .assistant(answer: parseMarkdown(text: "goodbye"), commentary: false),
            actions: TranscriptActions(), inputs: CardInputs()
        ).height(width: h.table.bounds.width)
        XCTAssertEqual(h.table.rect(ofRow: 20).height, measured)
    }

    func testStoppingFinishesTheRevealOfTheKeptText() {
        let h = harness()
        let partial = String(mixedAnswer.prefix(400))
        h.apply([.stream(change: MarkdownStream().update(text: partial))])
        run(h, seconds: 0.05)
        XCTAssertFalse(h.controller.answer!.reveal.isDone)
        // Stop: the partial text is kept as a progress note, then the marker.
        h.apply([
            .append(rows: [
                TranscriptRow(seq: 21, item: .assistant(answer: parseMarkdown(text: partial), commentary: true)),
                TranscriptRow(seq: 22, item: .marker(text: "Stopped", tone: .info)),
            ]),
            .counts(total: 22, newer: 0),
            .stream(change: .end),
        ])
        XCTAssertEqual(h.controller.revealing?.seq, 21)
        run(h, seconds: StreamReveal.finishTime + 0.25) { XCTAssertTrue(h.lastRowFullyVisible) }
        XCTAssertNil(h.controller.revealing)
        XCTAssertFalse(h.controller.needsFrames)
    }

    func testFinishedBlocksKeepTheirViewsWhileTheTailGrows() {
        let h = harness()
        let stream = MarkdownStream()
        var text = "First paragraph.\n\nSecond one.\n\n"
        h.apply([.stream(change: stream.update(text: text))])
        run(h, seconds: 1)
        let view = h.table.view(atColumn: 0, row: streamingIndex, makeIfNecessary: false)!
        let first = view.subviews.first { $0 is MarkdownPartView }
        XCTAssertNotNil(first)
        for word in 0..<20 {
            text += "word\(word) "
            h.apply([.stream(change: stream.update(text: text))])
            run(h, seconds: 0.05)
        }
        let again = h.table.view(atColumn: 0, row: streamingIndex, makeIfNecessary: false)!
        XCTAssertTrue(again === view, "the row stays")
        XCTAssertTrue(again.subviews.contains { $0 === first }, "the finished block's view stays")
    }

    func testMeasuringALongAnswerCostsPerBlockNotPerFrame() {
        let h = harness()
        let stream = MarkdownStream()
        var text = ""
        let before = h.controller.measurements
        let paragraphs = 80
        for n in 0..<paragraphs {
            text += "Paragraph \(n) of a long answer, with a few words in it.\n\n"
            h.apply([.stream(change: stream.update(text: text))])
            run(h, seconds: 0.1)
        }
        let spent = h.controller.measurements - before
        // Each block measured while it reveals (a few frames) and once
        // whole, never every block on every frame.
        XCTAssertLessThan(spent, paragraphs * 20, "\(spent) measurements")
    }

    func testScrolledBackNothingMovesWhileTextFlowsIn() {
        let h = harness()
        h.userScroll(toTop: h.table.rect(ofRow: 5).minY + 7)
        XCTAssertFalse(h.controller.state.isFollowing)
        let anchor = h.firstVisibleSeq!
        let position = h.position(of: anchor)
        h.apply([.stream(change: MarkdownStream().update(text: mixedAnswer))])
        run(h, seconds: 1) { XCTAssertEqual(h.position(of: anchor), position) }
    }

    // MARK: Reduce Motion

    /// Streams an answer and counts the frames in which the row showed
    /// less than its measured height (easing toward it).
    private func easedFrames(_ h: TranscriptHarness) -> (eased: Int, fading: Bool) {
        h.apply([.stream(change: MarkdownStream().update(text: mixedAnswer))])
        var eased = 0
        var fading = false
        run(h, seconds: 0.5) {
            let shown = h.table.rect(ofRow: streamingIndex).height
            let measured = h.controller.answer!.height(width: h.table.bounds.width)
            if shown < measured { eased += 1 }
            if !h.controller.answer!.reveal.isDone { fading = true }
            XCTAssertTrue(h.lastRowFullyVisible)
        }
        return (eased, fading)
    }

    func testReduceMotionKeepsTheFadeButNotTheGlide() {
        Motion.systemReducesMotion = { true }
        let (eased, fading) = easedFrames(harness())
        XCTAssertEqual(eased, 0, "the row takes its height at once")
        XCTAssertTrue(fading, "the text still flows in")
    }

    func testPlayAnimationsBringsTheGlideBack() {
        Motion.systemReducesMotion = { true }
        Motion.alwaysAnimate = true
        let (eased, _) = easedFrames(harness())
        XCTAssertGreaterThan(eased, 0, "the row eases toward its height")
    }

    func testWithoutReduceMotionTheRowGlides() {
        let (eased, _) = easedFrames(harness())
        XCTAssertGreaterThan(eased, 0)
    }
}
