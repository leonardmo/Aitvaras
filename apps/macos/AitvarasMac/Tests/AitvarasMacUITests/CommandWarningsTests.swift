import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Warnings about commands (D30) on rows, cards and the activity log.
@MainActor
final class CommandWarningsTests: XCTestCase {
    private let warnings = ["Uses admin rights", "Deletes files"]
    private let line = "⚠ Uses admin rights · Deletes files"

    func testNoWarningsNoLine() {
        XCTAssertNil(CommandWarnings.line([]))
        XCTAssertEqual(CommandWarnings.line(warnings), line)
    }

    /// D33: a call that ran in Full access and that the reviewer would have
    /// stopped says so under its row, with the reason, and is measured.
    func testAFlaggedCallSaysWhatTheReviewerWouldHaveDone() {
        func tool(_ flagged: String?) -> TranscriptItem {
            .tool(
                name: "Bash", summary: "make deploy", state: .succeeded, reason: nil, output: "",
                outputCut: false, warnings: [], flagged: flagged)
        }
        let plain = TranscriptLayouts.layout(tool(nil), actions: TranscriptActions())
        let flagged = TranscriptLayouts.layout(tool("You didn't ask to deploy."), actions: TranscriptActions())
        XCTAssertFalse(texts(plain).contains { $0.contains("reviewer") })
        XCTAssertTrue(texts(flagged).contains(
            "⚠︎ The reviewer would have stopped this: You didn't ask to deploy."))
        XCTAssertGreaterThan(flagged.height(width: 600), plain.height(width: 600))
    }

    func testCommandRowsAndCardsShowTheirWarnings() {
        func tool(_ warnings: [String]) -> TranscriptItem {
            .tool(
                name: "Bash", summary: "sudo rm x", state: .succeeded, reason: nil, output: "",
                outputCut: false, warnings: warnings)
        }
        func card(_ warnings: [String]) -> TranscriptItem {
            .approval(
                request: "r", cardId: "c", tool: "Bash", summary: "sudo rm x", detail: "{}",
                warnings: warnings, canAllowForProject: true, answered: false, actionable: true,
                reviewing: nil, blocked: nil)
        }
        for item in [tool, card] {
            let plain = TranscriptLayouts.layout(item([]), actions: TranscriptActions())
            let warned = TranscriptLayouts.layout(item(warnings), actions: TranscriptActions())
            XCTAssertFalse(texts(plain).contains { $0.contains("⚠") })
            XCTAssertTrue(texts(warned).contains(line))
            // Measured, so nothing is cut off.
            XCTAssertGreaterThan(warned.height(width: 600), plain.height(width: 600))
        }
    }

    func testActivityRowsShowWarningsFirstAndDropThemOnReuse() {
        let view = ActivityRowView()
        view.frame = NSRect(x: 0, y: 0, width: 400, height: 44)
        var entry = row(1)
        entry.warnings = ["2 deleted files"]
        view.show(entry, highlighted: false)
        XCTAssertTrue(labels(view).contains { $0.hasPrefix("⚠ 2 deleted files · Ran automatically") })
        view.show(row(2), highlighted: false)
        XCTAssertFalse(labels(view).contains { $0.contains("⚠") })
        XCTAssertTrue(labels(view).contains { $0.hasPrefix("Ran automatically") })
    }

    private func texts(_ layout: RowLayout) -> [String] {
        layout.parts.compactMap {
            switch $0 {
            case .text(let text): text.string
            case .card(let content, _):
                if case .request(let request) = content.body { CommandWarnings.line(request.warnings) } else { nil }
            default: nil
            }
        }
    }

    private func labels(_ view: NSView) -> [String] {
        view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
    }
}
