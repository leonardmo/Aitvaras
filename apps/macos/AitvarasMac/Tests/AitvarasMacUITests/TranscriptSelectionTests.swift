import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// T1: a drag selects across rows like a document.
@MainActor
final class TranscriptSelectionTests: XCTestCase {
    private typealias Position = TranscriptSelection.Position

    private func answer(_ seq: UInt64, _ text: String) -> TranscriptRow {
        TranscriptRow(seq: seq, item: .assistant(answer: parseMarkdown(text: text), commentary: false))
    }

    private func show(_ rows: [TranscriptRow], in h: TranscriptHarness) {
        h.controller.tableView.pasteboard = NSPasteboard(name: .init("aitvaras-tests-\(UUID())"))
        h.apply([.reset(
            rows: rows, total: rows.last?.seq ?? 0, newer: 0, live: TranscriptLive(state: .seen), streaming: nil)])
        // Row views exist only in a window that is on screen.
        h.window.orderBack(nil)
        h.window.displayIfNeeded()
    }

    private var table: (TranscriptHarness) -> TranscriptTableView { { $0.controller.tableView } }

    private func fields(_ h: TranscriptHarness, _ seq: UInt64) -> [NSTextField] {
        table(h).visibleFields().first { $0.seq == seq }?.fields ?? []
    }

    /// A place in a field, in window coordinates: `x` from its leading
    /// edge, in its line `line`.
    private func point(_ field: NSTextField, x: CGFloat, line: CGFloat = 0) -> NSPoint {
        let y = 8 + line * 20
        return field.convert(NSPoint(x: x, y: field.isFlipped ? y : field.bounds.height - y), to: nil)
    }

    /// Presses, drags and lets go as the event loop delivers it.
    private func drag(
        _ h: TranscriptHarness, from: NSPoint, to points: [NSPoint], clicks: Int = 1,
        modifiers: NSEvent.ModifierFlags = []
    ) {
        func event(_ type: NSEvent.EventType, _ at: NSPoint) -> NSEvent {
            NSEvent.mouseEvent(
                with: type, location: at, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: h.window.windowNumber, context: nil, eventNumber: 0, clickCount: clicks, pressure: 1)!
        }
        for point in points { h.window.postEvent(event(.leftMouseDragged, point), atStart: false) }
        h.window.postEvent(event(.leftMouseUp, points.last ?? from), atStart: false)
        table(h).mouseDown(with: event(.leftMouseDown, from))
    }

    private func copied(_ h: TranscriptHarness) -> String? {
        table(h).pasteboard.clearContents()
        table(h).copy(nil)
        return table(h).pasteboard.string(forType: .string)
    }

    private func marked(_ field: NSTextField) -> String {
        var text = ""
        let shown = field.attributedStringValue
        shown.enumerateAttribute(.backgroundColor, in: NSRange(location: 0, length: shown.length)) { color, range, _ in
            if color as? NSColor == .selectedTextBackgroundColor {
                text += (shown.string as NSString).substring(with: range)
            }
        }
        return text
    }

    func testTheRangeCoversWholeFieldsBetweenTheEnds() {
        let ends = (start: Position(seq: 10, field: 0, index: 3), end: Position(seq: 30, field: 1, index: 4))
        func range(_ seq: UInt64, _ field: Int, _ length: Int) -> NSRange? {
            TranscriptSelection.range(seq: seq, field: field, length: length, ends: ends)
        }
        XCTAssertEqual(range(10, 0, 10), NSRange(location: 3, length: 7))
        XCTAssertEqual(range(20, 0, 8), NSRange(location: 0, length: 8))
        XCTAssertEqual(range(30, 0, 8), NSRange(location: 0, length: 8))
        XCTAssertEqual(range(30, 1, 8), NSRange(location: 0, length: 4))
        XCTAssertNil(range(9, 0, 8), "before")
        XCTAssertNil(range(30, 2, 8), "after")
        XCTAssertNil(range(10, 0, 2), "the text got shorter than where it began")
    }

    /// The character under the pointer is the one drawn there, in every
    /// line of wrapped text: AppKit's own editor for the field agrees.
    func testAClickFindsTheDrawnCharacterInWrappedText() throws {
        let h = TranscriptHarness(width: 420)
        let words = (0..<60).map { "word\($0)" }.joined(separator: " ")
        show([answer(1, words)], in: h)
        let field = try XCTUnwrap(fields(h, 1).first)
        let probes = stride(from: CGFloat(6), to: field.bounds.height, by: 9).flatMap { y in
            stride(from: CGFloat(3), to: field.bounds.width, by: 23).map { NSPoint(x: $0, y: y) }
        }
        let found = probes.map { TranscriptSelection.index(in: field, at: $0) }
        field.selectText(nil)
        let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
        for (probe, index) in zip(probes, found) {
            let drawn = editor.characterIndexForInsertion(at: editor.convert(probe, from: field))
            XCTAssertLessThanOrEqual(abs(drawn - index), 1, "\(probe)")
        }
    }

    /// The rows' texts are the views' fields, one to one: a selection made
    /// on screen copies the same text.
    func testEveryFieldOnScreenHasItsTextInTheLayout() {
        let h = TranscriptHarness(width: 700, height: 1_600)
        let text = """
            First with `code` and $x^2$.

            1. one
            2. two

            > quoted

            ```swift
            let a = 1
            ```

            $$\\frac{1}{2}$$

            $$\\notacommand{$$

            | A | B |
            |---|---|
            | 1 | 2 |

            ---

            Last.
            """
        let rows = [
            TranscriptRow(seq: 1, item: .user(text: "Hello", accepted: true, attachments: [])),
            answer(2, text), tool(3, outputLines: 3),
            TranscriptRow(seq: 4, item: .marker(text: "Stopped by you", tone: .warning)),
        ]
        show(rows, in: h)
        for (index, row) in rows.enumerated() {
            XCTAssertEqual(
                fields(h, row.seq).map(\.attributedStringValue.string),
                h.controller.layout(ofRow: index).fields.map(\.text.string), "row \(row.seq)")
        }
    }

    func testADragAcrossMessagesCopiesParagraphsListsTablesAndFormulas() throws {
        let h = TranscriptHarness(width: 700, height: 1_200)
        show([
            answer(1, "Alpha beta.\n\nSecond $x^2$ here.\n\n1. one\n2. two"),
            answer(2, "| A | B |\n|---|---|\n| 1 | 2 |\n\n```sh\nmake test\n```\n\n$$a+b$$\n\nGamma delta."),
        ], in: h)
        let first = try XCTUnwrap(fields(h, 1).first), last = try XCTUnwrap(fields(h, 2).last)
        drag(h, from: point(first, x: 1), to: [point(last, x: 500)])
        XCTAssertEqual(copied(h), """
            Alpha beta.

            Second $x^2$ here.

            1. one
            2. two

            A\tB
            1\t2

            make test

            $$a+b$$

            Gamma delta.
            """)
        XCTAssertEqual(marked(first), "Alpha beta.")
        XCTAssertEqual(marked(last), "Gamma delta.")
        // Upwards is the same.
        drag(h, from: point(last, x: 500), to: [point(first, x: 1)])
        XCTAssertTrue(copied(h)?.hasPrefix("Alpha beta.") == true)
        XCTAssertTrue(copied(h)?.hasSuffix("Gamma delta.") == true)
    }

    func testADragCanBeginBesideTheText() throws {
        let h = TranscriptHarness(width: 700)
        show([answer(1, "Alpha beta.\n\nGamma delta.")], in: h)
        let both = fields(h, 1)
        let first = try XCTUnwrap(both.first), last = try XCTUnwrap(both.last)
        var margin = point(first, x: 0)
        margin.x = 3
        drag(h, from: margin, to: [point(last, x: 500)])
        XCTAssertEqual(copied(h), "Alpha beta.\n\nGamma delta.")
    }

    func testAClickClearsAndCopiesNothing() throws {
        let h = TranscriptHarness(width: 700)
        show([answer(1, "Alpha beta.")], in: h)
        let field = try XCTUnwrap(fields(h, 1).first)
        drag(h, from: point(field, x: 1), to: [point(field, x: 500)])
        XCTAssertEqual(copied(h), "Alpha beta.")
        drag(h, from: point(field, x: 30), to: [])
        XCTAssertNil(copied(h))
        XCTAssertEqual(marked(field), "")
    }

    func testDoubleAndTripleClicksAndShift() throws {
        let h = TranscriptHarness(width: 700)
        show([answer(1, "Alpha beta gamma."), answer(2, "Delta.")], in: h)
        let field = try XCTUnwrap(fields(h, 1).first)
        drag(h, from: point(field, x: 45), to: [], clicks: 2)
        XCTAssertEqual(copied(h), "beta")
        // On by words, from the whole first one.
        drag(h, from: point(field, x: 45), to: [point(field, x: 5)], clicks: 2)
        XCTAssertEqual(copied(h), "Alpha beta")
        drag(h, from: point(field, x: 45), to: [], clicks: 3)
        XCTAssertEqual(copied(h), "Alpha beta gamma.")
        let other = try XCTUnwrap(fields(h, 2).first)
        drag(h, from: point(other, x: 500), to: [], modifiers: .shift)
        XCTAssertEqual(copied(h), "Alpha beta gamma.\n\nDelta.")
    }

    /// Rows are drawn anew when they scroll in or change: the selection is
    /// still there, on screen and for Copy.
    func testTheSelectionSurvivesScrollingAndUpdates() throws {
        let h = TranscriptHarness(width: 700)
        show((1...120).map { answer($0, "Message number \($0).") }, in: h)
        h.userScroll(toTop: 0)
        let first = try XCTUnwrap(fields(h, 1).first), third = try XCTUnwrap(fields(h, 3).first)
        drag(h, from: point(first, x: 1), to: [point(third, x: 600)])
        let wanted = "Message number 1.\n\nMessage number 2.\n\nMessage number 3."
        XCTAssertEqual(copied(h), wanted)
        h.userScroll(toTop: h.bottom)
        XCTAssertEqual(copied(h), wanted, "out of view")
        h.userScroll(toTop: 0)
        XCTAssertEqual(marked(try XCTUnwrap(fields(h, 2).first)), "Message number 2.")
        h.apply([.update(rows: [answer(2, "Changed.")])])
        XCTAssertEqual(marked(try XCTUnwrap(fields(h, 2).first)), "Changed.")
        // The window moved on: what left it is copied as it was.
        h.apply([.trimFront(count: 2)])
        XCTAssertEqual(copied(h), "Message number 1.\n\nChanged.\n\nMessage number 3.")
    }

    func testStreamingTextIsSelectedAndStaysSoWhenItIsStored() throws {
        let h = TranscriptHarness(width: 700)
        show([answer(1, "Before.")], in: h)
        let stream = MarkdownStream()
        h.apply([.live(live: TranscriptLive(state: .running)),
                 .stream(change: stream.update(text: "Streaming words.\n\nMore of"))])
        let field = try XCTUnwrap(fields(h, 2).first)
        drag(h, from: point(field, x: 1), to: [point(field, x: 600)])
        XCTAssertEqual(copied(h), "Streaming words.")
        h.apply([.stream(change: stream.update(text: "Streaming words.\n\nMore of it, and on"))])
        XCTAssertEqual(marked(try XCTUnwrap(fields(h, 2).first)), "Streaming words.")
        h.apply([
            .append(rows: [answer(2, "Streaming words.\n\nMore of it, and on.")]),
            .counts(total: 2, newer: 0), .stream(change: .end),
        ])
        XCTAssertEqual(marked(try XCTUnwrap(fields(h, 2).first)), "Streaming words.")
        XCTAssertEqual(copied(h), "Streaming words.")
    }

    func testALinkOpensOnAClickAndIsSelectedByADrag() throws {
        var opened: [String] = []
        let before = FilePreview.open
        defer { FilePreview.open = before }
        FilePreview.open = { opened.append($0) }
        let h = TranscriptHarness(width: 700)
        show([TranscriptRow(seq: 1, item: .tool(
            name: "Read", summary: "src/main.rs", state: .succeeded, reason: nil, output: "", outputCut: false,
            warnings: [], files: ["src/main.rs"]))], in: h)
        let field = try XCTUnwrap(fields(h, 1).first)
        drag(h, from: point(field, x: 60), to: [])
        XCTAssertEqual(opened, ["src/main.rs"])
        drag(h, from: point(field, x: 1), to: [point(field, x: 60), point(field, x: 600)])
        XCTAssertEqual(opened, ["src/main.rs"], "a drag opens nothing")
        XCTAssertEqual(copied(h), "Read  src/main.rs")
        drag(h, from: point(field, x: 1), to: [])
        drag(h, from: point(field, x: 80), to: [], modifiers: .shift)
        XCTAssertEqual(opened, ["src/main.rs"], "⇧ click only selects")
        XCTAssertNotNil(copied(h))
    }

    /// Only the link itself opens: the field is as wide as the column.
    func testAClickBesideOrBelowALinkOpensNothing() throws {
        var opened: [String] = []
        let before = FilePreview.open
        defer { FilePreview.open = before }
        FilePreview.open = { opened.append($0) }
        let h = TranscriptHarness(width: 700)
        show([
            TranscriptRow(seq: 1, item: .tool(
                name: "Read", summary: "src/main.rs", state: .succeeded, reason: nil, output: "", outputCut: false,
                warnings: [], files: ["src/main.rs"])),
            answer(2, "See [the docs](https://example.com/a)"),
        ], in: h)
        let file = try XCTUnwrap(fields(h, 1).first)
        drag(h, from: point(file, x: file.bounds.width - 5), to: [])
        XCTAssertEqual(opened, [])
        let web = try XCTUnwrap(fields(h, 2).first)
        func link(_ x: CGFloat, _ y: CGFloat) -> Any? { TranscriptSelection.link(in: web, at: NSPoint(x: x, y: y)) }
        XCTAssertNotNil(link(50, web.bounds.midY))
        XCTAssertNil(link(10, web.bounds.midY), "the words before it")
        XCTAssertNil(link(web.bounds.width - 5, web.bounds.midY))
        // A field taller than its text, as a row with a tall neighbor.
        web.setFrameSize(NSSize(width: web.bounds.width, height: web.bounds.height + 60))
        XCTAssertNil(link(50, web.isFlipped ? web.bounds.height - 4 : 4), "below the last line")
    }

    func testRowsLeavingAtTheEndAreStillCopied() throws {
        let h = TranscriptHarness(width: 700)
        show((1...8).map { answer($0, "Row \($0).") }, in: h)
        func text(_ rows: ClosedRange<Int>) -> String { rows.map { "Row \($0)." }.joined(separator: "\n\n") }
        drag(h, from: point(try XCTUnwrap(fields(h, 2).first), x: 1), to: [point(try XCTUnwrap(fields(h, 7).first), x: 500)])
        h.apply([.trimBack(count: 3)])
        XCTAssertEqual(copied(h), text(2...7))
        show((1...8).map { answer($0, "Row \($0).") }, in: h)
        drag(h, from: point(try XCTUnwrap(fields(h, 7).first), x: 500), to: [])
        h.apply([.trimBack(count: 3)])
        drag(h, from: point(try XCTUnwrap(fields(h, 2).first), x: 1), to: [], modifiers: .shift)
        XCTAssertEqual(copied(h), text(2...7))
    }

    /// ⇧ click goes from where the last click was, and never leaves out
    /// what lies between.
    func testShiftClickSelectsFromTheLastClickAndSkipsNothing() throws {
        let h = TranscriptHarness(width: 700)
        show((1...6).map { answer($0, "Row \($0).") }, in: h)
        drag(h, from: point(try XCTUnwrap(fields(h, 1).first), x: 0), to: [])
        XCTAssertNil(copied(h))
        // Rows the click never touched leave the window.
        h.apply([.trimFront(count: 3)])
        drag(h, from: point(try XCTUnwrap(fields(h, 5).first), x: 500), to: [], modifiers: .shift)
        XCTAssertEqual(copied(h), (1...5).map { "Row \($0)." }.joined(separator: "\n\n"))
        // Jumped somewhere else: the rows between were never here.
        h.apply([.reset(
            rows: (40...45).map { answer($0, "Row \($0).") }, total: 45, newer: 0, live: TranscriptLive(state: .seen),
            streaming: nil)])
        XCTAssertEqual(copied(h), (1...5).map { "Row \($0)." }.joined(separator: "\n\n"), "the jump keeps the selection")
        drag(h, from: point(try XCTUnwrap(fields(h, 41).first), x: 500), to: [], modifiers: .shift)
        XCTAssertNil(copied(h))
        drag(h, from: point(try XCTUnwrap(fields(h, 42).first), x: 500), to: [], modifiers: .shift)
        XCTAssertEqual(copied(h), "Row 42.")
    }

    func testAJumpKeepsSelectedStreamingText() throws {
        let h = TranscriptHarness(width: 700)
        show([answer(1, "Row 1.")], in: h)
        h.apply([.stream(change: .start(streaming: Streaming(committed: [], tail: parseMarkdown(text: "Still writing").blocks)))])
        h.window.displayIfNeeded()
        drag(h, from: point(try XCTUnwrap(fields(h, 1).first), x: 0),
             to: [point(try XCTUnwrap(fields(h, 2).first), x: 600)])
        XCTAssertEqual(copied(h), "Row 1.\n\nStill writing")
        h.apply([.reset(
            rows: (40...45).map { answer($0, "Row \($0).") }, total: 45, newer: 0, live: TranscriptLive(state: .seen),
            streaming: nil)])
        XCTAssertEqual(copied(h), "Row 1.\n\nStill writing")
    }

    func testAPlainClickKeepsNoWholeChat() {
        let selection = TranscriptSelection()
        let text = [TranscriptSelection.Field(text: NSAttributedString(string: "x"))]
        selection.start(at: .init(seq: 1, field: 0, index: 0))
        for seq in 1...UInt64(TranscriptSelection.mostKept + 1) { selection.keep(seq, text) }
        // The text of a row in between is missing: it starts anew.
        selection.move(to: .init(seq: UInt64(TranscriptSelection.mostKept + 1), field: 0, index: 1)) { _ in false }
        XCTAssertTrue(selection.isEmpty)
        selection.start(at: .init(seq: 1, field: 0, index: 0))
        for seq in 1...10 { selection.keep(UInt64(seq), text) }
        selection.move(to: .init(seq: 10, field: 0, index: 1)) { _ in false }
        XCTAssertFalse(selection.isEmpty)
    }

    func testSpacePreviewsTheSelectedFileLink() throws {
        var opened: [String] = []
        let before = FilePreview.open
        defer { FilePreview.open = before }
        FilePreview.open = { opened.append($0) }
        let h = TranscriptHarness(width: 700)
        show([TranscriptRow(seq: 1, item: .tool(
            name: "Read", summary: "src/main.rs", state: .succeeded, reason: nil, output: "", outputCut: false,
            warnings: [], files: ["src/main.rs"]))], in: h)
        let field = try XCTUnwrap(fields(h, 1).first)
        let space = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: h.window.windowNumber,
            context: nil, characters: " ", charactersIgnoringModifiers: " ", isARepeat: false, keyCode: 49))
        drag(h, from: point(field, x: 5), to: [], clicks: 2)
        table(h).keyDown(with: space)
        XCTAssertEqual(opened, [], "not on the link")
        drag(h, from: point(field, x: 60), to: [], clicks: 2)
        table(h).keyDown(with: space)
        XCTAssertEqual(opened, ["src/main.rs"])
    }
}
