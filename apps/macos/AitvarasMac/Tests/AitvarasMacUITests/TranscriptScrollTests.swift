import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

func message(_ seq: UInt64, lines: Int = 1) -> TranscriptRow {
    let text = (1...lines).map { "Line \($0) of message \(seq), long enough to wrap on narrow windows." }
        .joined(separator: "\n")
    return TranscriptRow(seq: seq, item: .assistant(answer: parseMarkdown(text: text), commentary: false))
}

func tool(_ seq: UInt64, outputLines: Int) -> TranscriptRow {
    let output = (0..<outputLines).map { "output \($0)" }.joined(separator: "\n")
    return TranscriptRow(
        seq: seq,
        item: .tool(
            name: "Bash", summary: "make test", state: .failed, reason: nil,
            output: output, outputCut: false, warnings: []))
}

func messages(_ range: ClosedRange<UInt64>) -> [TranscriptRow] {
    range.map { message($0, lines: Int($0 % 3) + 1) }
}

private let idle = TranscriptLive(state: .seen)

/// The transcript in an offscreen window, fed patches as the core sends
/// them, with the core's window requests recorded.
@MainActor
final class TranscriptHarness {
    let window: NSWindow
    let controller: TranscriptListController
    private(set) var requests: [WindowRequest] = []

    init(width: CGFloat = 600, height: CGFloat = 400, motion: TranscriptMotion = .instant) {
        _ = NSApplication.shared
        var record: (WindowRequest) -> Void = { _ in }
        controller = TranscriptListController(request: { record($0) }, motion: motion)
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = controller.scrollView
        record = { [unowned self] in requests.append($0) }
        layout()
    }

    var table: NSTableView { controller.tableView }
    var viewport: NSRect { controller.scrollView.contentView.bounds }

    func apply(_ patches: [TranscriptPatch]) {
        controller.apply(patches)
        layout()
    }

    func layout() { window.contentView?.layoutSubtreeIfNeeded() }

    func resize(width: CGFloat? = nil, height: CGFloat? = nil) {
        window.setContentSize(NSSize(
            width: width ?? window.contentLayoutRect.width,
            height: height ?? window.contentLayoutRect.height))
        layout()
    }

    func userScroll(toTop y: CGFloat) {
        let clip = controller.scrollView.contentView
        clip.scroll(to: NSPoint(x: 0, y: y))
        controller.scrollView.reflectScrolledClipView(clip)
        layout()
    }

    var bottom: CGFloat { table.frame.height - viewport.height }

    var lastRowFullyVisible: Bool {
        let count = table.numberOfRows
        guard count > 0 else { return true }
        let last = table.rect(ofRow: count - 1)
        return last.minY >= viewport.minY - 0.5 && last.maxY <= viewport.maxY + 0.5
            || (last.height > viewport.height && abs(last.maxY - viewport.maxY) < 0.5)
    }

    func position(of seq: UInt64) -> CGFloat? {
        guard let index = controller.window.index(of: seq) else { return nil }
        return table.rect(ofRow: index).minY - viewport.minY
    }

    var firstVisibleSeq: UInt64? {
        let index = table.row(at: NSPoint(x: 0, y: viewport.minY))
        return index >= 0 && index < controller.window.rows.count
            ? controller.window.rows[index].seq : nil
    }
}

@MainActor
final class TranscriptScrollTests: XCTestCase {
    func testFindKeepsAnUnsentAnswerAcrossDistantWindows() {
        let h = TranscriptHarness()
        let question = QuestionView(id: "q", prompt: "Which?", options: [], multiple: false, freeText: true)
        let card = TranscriptRow(seq: 1000, item: .questions(
            request: "question", questions: [question], answered: false, actionable: true))
        let tail = TranscriptPatch.reset(rows: messages(851...999) + [card], total: 1000,
                                         newer: 0, live: idle, streaming: nil)
        h.apply([tail])
        guard case .card(_, let inputs) = h.controller.layout(ofRow: 149).parts.first else {
            return XCTFail("missing question")
        }
        inputs.type("Draft", in: question)
        h.controller.showMatch(15, preview: "message")
        h.apply([.reset(rows: messages(1...60), total: 1000, newer: 940, live: idle, streaming: nil)])
        h.controller.jumpToLatest()
        h.apply([tail])
        guard case .card(_, let returned) = h.controller.layout(ofRow: 149).parts.first else {
            return XCTFail("missing question")
        }
        XCTAssertEqual(returned.values(for: question), ["Draft"])
    }

    func testFindRequestsUnloadedHistoryAndTemporarilyUnfoldsTheWholeTool() throws {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(851...1000), total: 1000, newer: 0, live: idle, streaming: nil)])
        h.controller.showMatch(15, preview: "output 2")
        XCTAssertEqual(h.requests, [.around(seq: 15, before: 300, after: 300)])
        var earlier = messages(1...60)
        var folded = tool(15, outputLines: 40)
        folded.grouped = true
        earlier[14] = folded
        h.apply([.reset(rows: earlier, total: 1000, newer: 940, live: idle, streaming: nil)])
        XCTAssertFalse(h.controller.state.isFollowing)
        XCTAssertEqual(try XCTUnwrap(h.position(of: 15)), 0, accuracy: 1)
        let layout = h.controller.layout(ofRow: 14)
        guard case .text(let output) = layout.parts.last else { return XCTFail("missing tool output") }
        XCTAssertTrue(output.string.hasPrefix("output 0\n"))
        XCTAssertTrue(output.string.hasSuffix("output 39"))
        h.userScroll(toTop: h.table.rect(ofRow: 20).minY)
        let before = try XCTUnwrap(h.position(of: 21))
        h.apply([.counts(total: 1001, newer: 941)])
        XCTAssertEqual(try XCTUnwrap(h.position(of: 21)), before, accuracy: 1)
        h.controller.clearMatch()
        XCTAssertTrue(h.controller.layout(ofRow: 14).parts.isEmpty)
        XCTAssertEqual(try XCTUnwrap(h.position(of: 21)), before, accuracy: 1)
    }

    /// D30: a running command's next output must not throw away what was
    /// asked about it.
    func testNewOutputKeepsACommandsExplanation() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...3) + [tool(4, outputLines: 1)], total: 4, newer: 0, live: idle, streaming: nil)])
        let explaining = h.controller.inputs(for: 4).explaining
        explaining.start({ try await Task.sleep(for: .seconds(60)); return nil })
        h.apply([.update(rows: [tool(4, outputLines: 2)])])
        XCTAssertTrue(h.controller.inputs(for: 4).explaining === explaining)
        // Another row in its place starts over.
        h.apply([.update(rows: [message(4, lines: 1)])])
        XCTAssertFalse(h.controller.inputs(for: 4).explaining === explaining)
    }

    /// News about a waiting card keeps its explanation; another card in the
    /// same row, even for the same request, starts over.
    func testAWaitingCardKeepsItsExplanationAndAnotherHasItsOwn() {
        func card(_ id: String, command: String, blocked: String? = nil) -> TranscriptRow {
            TranscriptRow(seq: 4, item: .approval(
                request: "0", cardId: id, tool: "shell", summary: "", detail: #"{"command":"\#(command)"}"#,
                warnings: [], canAllowForProject: false, answered: false, actionable: true,
                reviewing: nil, blocked: blocked, unreviewed: nil))
        }
        let h = TranscriptHarness()
        let first = card("a", command: "npm test")
        h.apply([.reset(rows: messages(1...3) + [first], total: 4, newer: 0, live: idle, streaming: nil)])
        let explaining = h.controller.inputs(for: 4).explaining
        h.apply([.update(rows: [card("a", command: "npm test", blocked: "Not asked for")])])
        XCTAssertTrue(h.controller.inputs(for: 4).explaining === explaining)
        h.apply([.update(rows: [card("b", command: "rm -rf build")])])
        XCTAssertFalse(h.controller.inputs(for: 4).explaining === explaining)
    }

    func testFollowingKeepsAGrowingToolRowVisible() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...40) + [tool(41, outputLines: 1)], total: 41, newer: 0, live: idle, streaming: nil)])
        XCTAssertTrue(h.lastRowFullyVisible)
        for lines in 2...12 {
            h.apply([.update(rows: [tool(41, outputLines: lines)])])
            XCTAssertTrue(h.lastRowFullyVisible, "\(lines) lines")
            XCTAssertTrue(h.controller.state.isFollowing)
        }
        XCTAssertEqual(h.requests, [], "following never re-requests")
    }

    func testFollowingKeepsStreamingTextVisibleAndSwapsItForTheRow() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...30), total: 30, newer: 0, live: idle, streaming: nil)])
        var text = ""
        let stream = MarkdownStream()
        for word in 0..<200 {
            text += "word\(word) "
            h.apply([.live(live: TranscriptLive(state: .running)), .stream(change: stream.update(text: text))])
            XCTAssertTrue(h.lastRowFullyVisible, "word \(word)")
        }
        XCTAssertEqual(h.table.numberOfRows, 31)
        // The message lands as a row in the same batch the text goes away.
        h.apply([
            .append(rows: [TranscriptRow(seq: 31, item: .assistant(answer: parseMarkdown(text: text), commentary: false))]),
            .counts(total: 31, newer: 0),
            .live(live: TranscriptLive(state: .finished)),
            .stream(change: .end),
        ])
        XCTAssertEqual(h.table.numberOfRows, 31)
        XCTAssertTrue(h.lastRowFullyVisible)
    }

    /// ⌘+ re-measures the rows in the new size: following keeps the end in
    /// view, scrolled back keeps the top row where it was, and the column
    /// grows with the text.
    func testTheChatTextSizeReMeasuresAndKeepsThePlace() {
        defer { Appearance.shared.resetChatTextSize() }
        let h = TranscriptHarness(width: 1200)
        h.apply([.reset(rows: messages(1...60), total: 60, newer: 0, live: idle, streaming: nil)])
        let columnBefore = RowLayout.column(in: 1200).width
        let heightBefore = h.table.rect(ofRow: 30).height
        Appearance.shared.chatSize = 18
        h.layout()
        XCTAssertGreaterThan(h.table.rect(ofRow: 30).height, heightBefore)
        XCTAssertGreaterThan(RowLayout.column(in: 1200).width, columnBefore)
        XCTAssertTrue(h.controller.state.isFollowing)
        XCTAssertTrue(h.lastRowFullyVisible)

        h.userScroll(toTop: h.table.rect(ofRow: 20).minY + 7)
        let anchor = h.firstVisibleSeq!
        let position = h.position(of: anchor)!
        let measured = h.controller.measurements
        Appearance.shared.resetChatTextSize()
        h.layout()
        XCTAssertEqual(h.firstVisibleSeq, anchor)
        XCTAssertEqual(h.position(of: anchor)!, position, accuracy: 0.5)
        XCTAssertFalse(h.controller.state.isFollowing)
        XCTAssertLessThanOrEqual(h.controller.measurements - measured, 2 * 60, "only the window's rows")
    }

    /// Text still streaming takes the new size too, not only stored rows.
    func testStreamingTextTakesTheNewChatTextSize() {
        defer { Appearance.shared.resetChatTextSize() }
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...3), total: 3, newer: 0, live: idle, streaming: nil)])
        let stream = MarkdownStream()
        let text = (0..<60).map { "word\($0)" }.joined(separator: " ") + "\n\nNext paragraph.\n\n"
        h.apply([.live(live: TranscriptLive(state: .running)), .stream(change: stream.update(text: text))])
        let font = { (h.controller.answer?.visible().first?.part.content).flatMap { content -> CGFloat? in
            if case .text(let string) = content {
                return (string.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)?.pointSize
            }
            return nil
        } }
        XCTAssertEqual(font(), 13)
        Appearance.shared.chatSize = 20
        XCTAssertEqual(font(), 20)
        XCTAssertTrue(h.lastRowFullyVisible)
    }

    func testScrolledBackNothingMovesWhenRowsChangeHeight() {
        let h = TranscriptHarness()
        var rows = messages(1...60)
        rows[9] = tool(10, outputLines: 1) // above the viewport
        rows[40] = tool(41, outputLines: 1) // below it
        h.apply([.reset(rows: rows, total: 60, newer: 0, live: idle, streaming: nil)])
        let top = h.table.rect(ofRow: 20).minY + 9 // mid-row
        h.userScroll(toTop: top)
        XCTAssertFalse(h.controller.state.isFollowing)
        let anchor = h.firstVisibleSeq!
        let position = h.position(of: anchor)!

        for lines in 2...12 {
            h.apply([.update(rows: [tool(10, outputLines: lines), tool(41, outputLines: lines)])])
            XCTAssertEqual(h.position(of: anchor), position, "\(lines) lines")
        }
        // Streaming and new rows at the end move nothing either.
        h.apply([.stream(change: MarkdownStream().update(text: "Thinking about it"))])
        h.apply([.append(rows: messages(61...70)), .counts(total: 70, newer: 0)])
        XCTAssertEqual(h.position(of: anchor), position)
        // Rows trimmed and added above (the window moving) don't either.
        h.apply([.trimFront(count: 5), .prepend(rows: [])])
        XCTAssertEqual(h.position(of: anchor), position)
    }

    func testWidthResizeWhileScrolledBackKeepsTheTopRow() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...120), total: 120, newer: 0, live: idle, streaming: nil)])
        h.userScroll(toTop: h.table.rect(ofRow: 50).minY + 4)
        let anchor = h.firstVisibleSeq!
        let position = h.position(of: anchor)!
        for width in stride(from: 320.0, through: 1_400.0, by: 97.0) {
            h.resize(width: width)
            XCTAssertEqual(h.position(of: anchor), position, "width \(width)")
        }
        XCTAssertFalse(h.controller.state.isFollowing)
    }

    /// Deep in a long answer the row's top is far away and moves as the text
    /// wraps anew: the line at the viewport's top is what stays, for a whole
    /// drag and back.
    func testWidthResizeKeepsTheLineBeingReadInALongAnswer() throws {
        let h = TranscriptHarness(width: 900)
        let sentence = "The merge waits for the event before it reads the log, so a slow runner has time. "
        let text = (1...12).map { "Part \($0). " + String(repeating: sentence, count: 6) }.joined(separator: "\n\n")
        let rows = messages(1...10) + [answer(11, text), answer(12)] + messages(13...30)
        h.apply([.reset(rows: rows, total: 30, newer: 0, live: idle, streaming: nil)])
        let row = h.table.rect(ofRow: 10)
        h.userScroll(toTop: row.minY + row.height / 2)
        let place = h.controller.layout(ofRow: 10).place(at: row.height / 2, width: h.viewport.width)
        XCTAssertNotNil(place.character)
        /// Where that line is drawn, from the row's top edge in the window.
        func line() -> CGFloat {
            h.table.rect(ofRow: 10).minY - h.viewport.minY
                + h.controller.layout(ofRow: 10).top(of: place, width: h.viewport.width)
        }
        let start = line()
        for width in Array(stride(from: 900.0, through: 340.0, by: -40.0)) + Array(stride(from: 340.0, through: 900.0, by: 40.0)) {
            h.resize(width: width)
            XCTAssertEqual(line(), start, accuracy: 1, "width \(width)")
        }
        XCTAssertEqual(h.viewport.minY, row.minY + row.height / 2, accuracy: 1, "back where it was")
        XCTAssertFalse(h.controller.state.isFollowing)
    }

    /// The same for the text size: the line stays, not the row's top (#554).
    func testAnotherTextSizeKeepsTheLineBeingReadInALongAnswer() {
        defer { Appearance.shared.resetChatTextSize() }
        let h = readingAfterAResize()
        h.userScroll(toTop: h.viewport.minY + 90)
        let start = h.viewport.minY - h.table.rect(ofRow: 10).minY
        let place = h.controller.layout(ofRow: 10).place(at: start, width: h.viewport.width)
        XCTAssertNotNil(place.character)
        for size in [14.0, 17, 20, 16, 13] {
            Appearance.shared.chatSize = size
            h.layout()
            XCTAssertEqual(
                h.table.rect(ofRow: 10).minY + h.controller.layout(ofRow: 10).top(of: place, width: h.viewport.width),
                h.viewport.minY, accuracy: 1, "size \(size)")
        }
        XCTAssertEqual(h.viewport.minY - h.table.rect(ofRow: 10).minY, start, accuracy: 1, "back where it was")
    }

    /// A long answer, scrolled to its middle, with the width changed once.
    private func readingAfterAResize() -> TranscriptHarness {
        let h = TranscriptHarness(width: 900)
        let sentence = "The merge waits for the event before it reads the log, so a slow runner has time. "
        let text = (1...12).map { "Part \($0). " + String(repeating: sentence, count: 6) }.joined(separator: "\n\n")
        let rows = messages(1...10) + [answer(11, text)] + messages(12...30)
        h.apply([.reset(rows: rows, total: 30, newer: 0, live: idle, streaming: nil)])
        let row = h.table.rect(ofRow: 10)
        h.userScroll(toTop: row.minY + row.height / 2)
        h.resize(width: 700)
        return h
    }

    /// Another text size keeps the line a resize kept, and the next resize goes
    /// on from it: sizes back and forth never wander off.
    func testAnotherTextSizeAfterAResizeIsWhereReadingGoesOn() {
        defer { Appearance.shared.resetChatTextSize() }
        let h = readingAfterAResize()
        let start = h.viewport.minY
        Appearance.shared.chatSize = 17
        h.layout()
        let top = h.viewport.minY
        XCTAssertNotEqual(top, start, accuracy: 20, "the text above is bigger")
        h.resize(height: 399)
        XCTAssertEqual(h.viewport.minY, top, accuracy: 0.5, "another height wraps nothing")
        h.resize(width: 640)
        h.resize(width: 700)
        XCTAssertEqual(h.viewport.minY, top, accuracy: 1, "the same line in the bigger text")
        Appearance.shared.resetChatTextSize()
        h.layout()
        XCTAssertEqual(h.viewport.minY, start, accuracy: 1, "back where it was")
    }

    func testMessagesAfterAResizeNearTheEndDontBringBackTheOldPlace() {
        let h = TranscriptHarness(width: 360)
        h.apply([.reset(rows: messages(1...30), total: 30, newer: 0, live: idle, streaming: nil)])
        h.userScroll(toTop: h.bottom - 60)
        h.resize(width: 1100)
        XCTAssertFalse(h.controller.state.isFollowing)
        h.apply([.append(rows: messages(31...45)), .counts(total: 45, newer: 0)])
        let seq = h.firstVisibleSeq!, position = h.position(of: seq)!
        h.resize(width: 1090)
        XCTAssertEqual(h.position(of: seq)!, position, accuracy: 1)
    }

    func testClosingFindAfterAResizeKeepsThePlace() {
        let h = readingAfterAResize()
        h.controller.showMatch(11, preview: "Part 6")
        h.layout()
        h.userScroll(toTop: h.table.rect(ofRow: 10).minY + 300)
        h.resize(width: 680)
        h.controller.clearMatch()
        h.layout()
        let place = h.controller.layout(ofRow: 10).place(at: h.viewport.minY - h.table.rect(ofRow: 10).minY, width: 680)
        h.resize(width: 670)
        XCTAssertEqual(
            h.table.rect(ofRow: 10).minY + h.controller.layout(ofRow: 10).top(of: place, width: 670),
            h.viewport.minY, accuracy: 1)
    }

    /// Reading the answer that is still being written.
    func testWidthResizeKeepsTheLineInTheStreamingAnswer() {
        let h = TranscriptHarness(width: 900)
        h.apply([.reset(rows: messages(1...5), total: 5, newer: 0, live: idle, streaming: nil)])
        let stream = MarkdownStream()
        var text = (0..<900).map { "word\($0)" }.joined(separator: " ")
        h.apply([.live(live: TranscriptLive(state: .running)), .stream(change: stream.update(text: text))])
        let row = h.table.rect(ofRow: 5)
        h.userScroll(toTop: row.minY + row.height / 2)
        XCTAssertFalse(h.controller.state.isFollowing)
        let place = h.controller.layout(ofRow: 5).place(at: row.height / 2, width: 900)
        for width in stride(from: 880.0, through: 500.0, by: -40.0) {
            text += " and more"
            h.apply([.stream(change: stream.update(text: text))])
            h.resize(width: width)
            XCTAssertEqual(
                h.table.rect(ofRow: 5).minY + h.controller.layout(ofRow: 5).top(of: place, width: width),
                h.viewport.minY, accuracy: 1, "width \(width)")
        }
    }

    /// The text being read is stored into a panel, where it takes no room.
    func testAStreamingAnswerStoredOutOfSightIsNoLongerThePlace() {
        let h = TranscriptHarness(width: 700, height: 300)
        h.apply([.reset(rows: messages(1...5), total: 5, newer: 0, live: idle, streaming: nil)])
        let text = (0..<900).map { "word\($0)" }.joined(separator: " ")
        h.apply([.live(live: TranscriptLive(state: .running)), .stream(change: MarkdownStream().update(text: text))])
        let row = h.table.rect(ofRow: 5)
        h.userScroll(toTop: row.minY + 40)
        h.resize(width: 690)
        var stored = message(6)
        stored.grouped = true
        h.apply([.append(rows: [stored] + messages(7...40)), .counts(total: 40, newer: 0), .stream(change: .end)])
        XCTAssertFalse(h.controller.state.isFollowing)
        let seq = h.firstVisibleSeq!, position = h.position(of: seq)!
        h.resize(width: 680)
        XCTAssertEqual(h.position(of: seq)!, position, accuracy: 1)
    }

    /// The place in a row, taken apart and put together again, at every
    /// height of every kind of part.
    func testAPlaceInARowIsFoundAgainAtTheSameWidth() {
        for row in [answer(1), tool(2, outputLines: 5), message(3, lines: 3)] {
            let layout = TranscriptLayouts.layout(row.item, actions: TranscriptActions())
            for y in stride(from: 0, to: layout.height(width: 700), by: 7) {
                XCTAssertEqual(layout.top(of: layout.place(at: y, width: 700), width: 700), y, accuracy: 0.5)
            }
        }
    }

    func testWidthResizeWhileFollowingKeepsTheBottom() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...120), total: 120, newer: 0, live: idle, streaming: nil)])
        for width in stride(from: 320.0, through: 1_400.0, by: 131.0) {
            h.resize(width: width)
            XCTAssertTrue(h.lastRowFullyVisible, "width \(width)")
            XCTAssertTrue(h.controller.state.isFollowing)
        }
    }

    /// A resize measures each row of the window once; a change measures
    /// only the changed row; scrolling measures nothing.
    func testMeasurementBudget() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...150), total: 150, newer: 0, live: idle, streaming: nil)])
        let afterLoad = h.controller.measurements
        XCTAssertLessThanOrEqual(afterLoad, 150)

        h.resize(width: 900)
        let resized = h.controller.measurements - afterLoad
        XCTAssertLessThanOrEqual(resized, 150)

        let before = h.controller.measurements
        h.apply([.update(rows: [message(150, lines: 4)])])
        XCTAssertEqual(h.controller.measurements - before, 1)

        let beforeScroll = h.controller.measurements
        h.userScroll(toTop: 0)
        h.userScroll(toTop: h.bottom / 2)
        XCTAssertEqual(h.controller.measurements, beforeScroll)
    }

    /// A row that changed while it was out of the window comes back as a
    /// new row, not an update: it's measured again, not taken from the cache.
    func testARowThatChangedOutsideTheWindowIsMeasuredAgain() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: [message(1, lines: 1)] + messages(2...60), total: 60, newer: 0, live: idle, streaming: nil)])
        let short = h.table.rect(ofRow: 0).height
        h.apply([.trimFront(count: 1)])
        h.apply([.prepend(rows: [message(1, lines: 12)])])
        XCTAssertEqual(h.controller.window.rows.first?.seq, 1)
        XCTAssertGreaterThan(h.table.rect(ofRow: 0).height, short + 50)
    }

    func testLeavingAndRejoiningTheBottom() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...80), total: 80, newer: 0, live: idle, streaming: nil)])
        h.userScroll(toTop: h.bottom - 100)
        XCTAssertFalse(h.controller.state.isFollowing)
        guard case .around = h.requests.last else { return XCTFail("\(h.requests)") }
        h.userScroll(toTop: h.bottom)
        XCTAssertTrue(h.controller.state.isFollowing)
        XCTAssertEqual(h.requests.last, .tail(rows: TranscriptListController.tailRows))
    }

    /// The composer floats over the end of the list: its last row stays
    /// above it as it grows, and nothing moves while scrolled back.
    func testTheListEndsAboveTheComposer() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: messages(1...60), total: 60, newer: 0, live: idle, streaming: nil)])
        func gap() -> CGFloat { h.viewport.maxY - h.table.rect(ofRow: 59).maxY }
        for inset: CGFloat in [100, 180, 90] {
            h.controller.bottomInset = inset
            h.layout()
            XCTAssertEqual(gap(), inset, accuracy: 0.5)
            XCTAssertTrue(h.controller.state.isFollowing)
        }
        h.apply([.append(rows: [message(61)]), .counts(total: 61, newer: 0)])
        XCTAssertEqual(h.viewport.maxY - h.table.rect(ofRow: 60).maxY, 90, accuracy: 0.5)

        h.userScroll(toTop: h.bottom - 200)
        XCTAssertFalse(h.controller.state.isFollowing)
        let top = h.viewport.minY
        h.controller.bottomInset = 160
        h.layout()
        XCTAssertEqual(h.viewport.minY, top)
        XCTAssertFalse(h.controller.state.isFollowing)
        // The end is past the last row by the composer's height.
        h.userScroll(toTop: h.bottom + 160)
        XCTAssertTrue(h.controller.state.isFollowing)
    }

    func testAShortChatStaysAtTheTop() {
        let h = TranscriptHarness()
        h.controller.bottomInset = 120
        h.apply([.reset(rows: [message(1)], total: 1, newer: 0, live: idle, streaming: nil)])
        XCTAssertEqual(h.viewport.minY, 0)
        XCTAssertTrue(h.controller.state.isFollowing)
    }

    func testCardButtonsCallTheActions() {
        let h = TranscriptHarness()
        var approved: [(String, Bool)] = []
        h.controller.actions = TranscriptActions(approve: { approved.append(($0, $1)) })
        let card = TranscriptRow(
            seq: 1,
            item: .approval(
                request: "r1", cardId: "card-1", tool: "Bash", summary: "make test",
                detail: "{}", warnings: [], canAllowForProject: true, answered: false, actionable: true,
                reviewing: nil, blocked: nil, unreviewed: nil))
        h.apply([.reset(rows: [card], total: 1, newer: 0, live: idle, streaming: nil)])
        guard case .card(let content, let inputs) = h.controller.layout(ofRow: 0).parts.first else {
            return XCTFail("not a card")
        }
        XCTAssertEqual(content.buttons.map(\.title), ["Always allow in this project", "Deny", "Allow once"])
        inputs.send(content.buttons[0].action)
        // One answer per card, also after its row is drawn again.
        guard case .card(let again, let same) = h.controller.layout(ofRow: 0).parts.first else {
            return XCTFail("not a card")
        }
        XCTAssertTrue(same.sent)
        same.send(again.buttons[2].action)
        XCTAssertEqual(approved.map(\.0), ["card-1"])
        XCTAssertEqual(approved.map(\.1), [true])
    }
}
