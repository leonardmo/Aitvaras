import AppKit
import XCTest
@testable import AitvarasMacUI

/// T1: a drag selects across rows like a document.
@MainActor
final class TranscriptSelectionTests: XCTestCase {
    private typealias Position = TranscriptSelection.Position

    private func field(_ text: String, width: CGFloat = 400) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.isSelectable = true
        field.font = .systemFont(ofSize: 13)
        field.frame = NSRect(x: 0, y: 0, width: width, height: 60)
        return field
    }

    func testTheRangeCoversWholeFieldsBetweenTheEnds() {
        let start = (1, Position(seq: 10, field: 0, index: 3))
        let end = (3, Position(seq: 30, field: 1, index: 4))
        XCTAssertEqual(TranscriptSelection.range(row: 1, field: 0, length: 10, start: start, end: end), NSRange(location: 3, length: 7))
        XCTAssertEqual(TranscriptSelection.range(row: 2, field: 0, length: 8, start: start, end: end), NSRange(location: 0, length: 8))
        XCTAssertEqual(TranscriptSelection.range(row: 3, field: 0, length: 8, start: start, end: end), NSRange(location: 0, length: 8))
        XCTAssertEqual(TranscriptSelection.range(row: 3, field: 1, length: 8, start: start, end: end), NSRange(location: 0, length: 4))
        XCTAssertNil(TranscriptSelection.range(row: 0, field: 0, length: 8, start: start, end: end), "before")
        XCTAssertNil(TranscriptSelection.range(row: 3, field: 2, length: 8, start: start, end: end), "after")
        XCTAssertNil(TranscriptSelection.range(row: 4, field: 0, length: 8, start: start, end: end), "after")
    }

    func testADragUpwardSelectsTheSameAsDownward() {
        let rows: [UInt64: Int] = [10: 0, 20: 1]
        let selection = TranscriptSelection()
        selection.start(at: Position(seq: 20, field: 0, index: 2))
        selection.extend(to: Position(seq: 10, field: 0, index: 5))
        let ordered = selection.ordered { rows[$0] }
        XCTAssertEqual(ordered?.0, Position(seq: 10, field: 0, index: 5))
        XCTAssertEqual(ordered?.1, Position(seq: 20, field: 0, index: 2))
    }

    func testHighlightingSelectsAcrossFieldsAndCopiesInOrder() {
        let first = field("Hello world")
        let second = field("Second message")
        let rows: [UInt64: Int] = [1: 0, 2: 1, 3: 2]
        let selection = TranscriptSelection()
        selection.start(at: Position(seq: 1, field: 0, index: 6))
        selection.extend(to: Position(seq: 3, field: 0, index: 6))
        // Row 2 is out of view: its whole text comes from the layout.
        selection.apply([(1, 0, [first]), (3, 2, [second])]) { rows[$0] }
        XCTAssertNotNil(first.attributedStringValue.attribute(.backgroundColor, at: 6, effectiveRange: nil))
        XCTAssertNil(first.attributedStringValue.attribute(.backgroundColor, at: 0, effectiveRange: nil))
        let text = selection.text(rows: [1, 2, 3], rowIndex: { rows[$0] }, whole: { $0 == 2 ? "Middle" : nil })
        XCTAssertEqual(text, "world\n\nMiddle\n\nSecond")
        selection.clear()
        XCTAssertNil(first.attributedStringValue.attribute(.backgroundColor, at: 6, effectiveRange: nil), "restored")
        XCTAssertTrue(selection.isEmpty)
    }

    func testAPointMapsToTheCharacterUnderIt() {
        let label = field("abcdefghij")
        XCTAssertEqual(TranscriptSelection.index(in: label, at: NSPoint(x: 0, y: 8)), 0)
        XCTAssertEqual(TranscriptSelection.index(in: label, at: NSPoint(x: 390, y: 8)), 10, "past the end")
        let middle = TranscriptSelection.index(in: label, at: NSPoint(x: 30, y: 8))
        XCTAssertTrue((3...6).contains(middle), "\(middle)")
        XCTAssertEqual(TranscriptSelection.index(in: label, at: NSPoint(x: 30, y: -5)), 0, "above")
        XCTAssertEqual(TranscriptSelection.index(in: label, at: NSPoint(x: 30, y: 59)), 10, "below the text")
    }

    func testALinkStaysClickable() {
        let label = field("")
        label.attributedStringValue = NSAttributedString(
            string: "see docs", attributes: [.link: URL(string: "https://example.org")!, .font: NSFont.systemFont(ofSize: 13)])
        XCTAssertTrue(TranscriptSelection.hasLink(in: label, at: NSPoint(x: 10, y: 8)))
        label.attributedStringValue = NSAttributedString(string: "plain", attributes: [.font: NSFont.systemFont(ofSize: 13)])
        XCTAssertFalse(TranscriptSelection.hasLink(in: label, at: NSPoint(x: 10, y: 8)))
    }
}
