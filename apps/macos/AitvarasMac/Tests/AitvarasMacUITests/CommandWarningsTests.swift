import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Warnings about commands (D30) on rows, cards and the activity log.
@MainActor
final class CommandWarningsTests: XCTestCase {
    private let warnings = ["Uses admin rights", "Deletes files"]
    private let line = "Uses admin rights, Deletes files"

    func testNoWarningsNoLine() {
        XCTAssertNil(CommandWarnings.line([]))
        XCTAssertEqual(CommandWarnings.line(warnings), line)
        XCTAssertNil(CommandWarnings.badge([]))
        XCTAssertTrue(CommandWarnings.badge(warnings)?.string.hasSuffix(line) == true, "a shield, then the words")
    }

    /// D33: a call that ran in Full access and that the reviewer would have
    /// stopped says so under its row without being opened, with the reason,
    /// and is measured.
    func testAFlaggedCallSaysWhatTheReviewerWouldHaveDone() {
        func tool(_ flagged: String?) -> TranscriptItem {
            .tool(
                name: "Bash", summary: "make deploy", state: .succeeded, reason: nil, output: "",
                outputCut: false, warnings: [], flagged: flagged)
        }
        let plain = TranscriptLayouts.layout(tool(nil), actions: TranscriptActions())
        let closed = TranscriptLayouts.layout(tool("You didn't ask to deploy."), actions: TranscriptActions())
        let open = TranscriptLayouts.layout(tool("You didn't ask to deploy."), actions: TranscriptActions(), expanded: true)
        XCTAssertNil(button(plain), "nothing to show")
        XCTAssertNil(button(closed), "the note isn't behind Show")
        for layout in [closed, open] {
            XCTAssertTrue(texts(layout).contains {
                $0.hasSuffix("The reviewer would have stopped this: You didn't ask to deploy.")
            })
        }
        XCTAssertGreaterThan(closed.height(width: 600), plain.height(width: 600))
    }

    /// T3: a command's warnings are a badge on its one line; a card lists
    /// them under its title.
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
                reviewing: nil, blocked: nil, unreviewed: nil)
        }
        let plainTool = TranscriptLayouts.layout(tool([]), actions: TranscriptActions())
        let warnedTool = TranscriptLayouts.layout(tool(warnings), actions: TranscriptActions())
        XCTAssertNil(trailing(plainTool))
        XCTAssertTrue(trailing(warnedTool)?.hasSuffix(line) == true)
        XCTAssertEqual(warnedTool.height(width: 600), plainTool.height(width: 600), "still one line")

        let plainCard = TranscriptLayouts.layout(card([]), actions: TranscriptActions())
        let warnedCard = TranscriptLayouts.layout(card(warnings), actions: TranscriptActions())
        XCTAssertFalse(texts(plainCard).contains(line))
        XCTAssertTrue(texts(warnedCard).contains(line))
        XCTAssertGreaterThan(warnedCard.height(width: 600), plainCard.height(width: 600))
    }

    /// S2: a call stopped before it ran has one status and no cancel text.
    func testACallThatNeverRanSaysSoOnce() {
        let layout = TranscriptLayouts.layout(
            .tool(name: "Bash", summary: "make", state: .notRun, reason: nil, output: "", outputCut: false, warnings: []),
            actions: TranscriptActions())
        XCTAssertEqual(trailing(layout), "Not run")
        XCTAssertNil(button(layout))
        XCTAssertEqual(layout.parts.count, 1)
    }

    private func line(of layout: RowLayout) -> QuietLine? {
        if case .line(let line) = layout.parts.first { line } else { nil }
    }

    private func trailing(_ layout: RowLayout) -> String? { line(of: layout)?.trailing?.string }

    private func button(_ layout: RowLayout) -> String? { line(of: layout)?.button?.title }

    func testActivityRowsShowWarningsFirstAndDropThemOnReuse() {
        let view = ActivityRowView()
        view.frame = NSRect(x: 0, y: 0, width: 400, height: 44)
        var entry = row(1)
        entry.warnings = ["2 deleted files"]
        view.show(entry, highlighted: false)
        XCTAssertTrue(labels(view).contains { $0.contains("2 deleted files   Ran automatically") })
        view.show(row(2), highlighted: false)
        XCTAssertFalse(labels(view).contains { $0.contains("deleted") })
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
