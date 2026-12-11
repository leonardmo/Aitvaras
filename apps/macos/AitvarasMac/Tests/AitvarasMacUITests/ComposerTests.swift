import AitvarasCore
import AitvarasTokens
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class ComposerTests: XCTestCase {
    private let utc: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }()
    /// A Tuesday, 22:13:20 UTC.
    private let now = Date(timeIntervalSince1970: 1_700_000_000)

    private func window(_ percent: UInt8, resetsIn seconds: Double?) -> UsageWindow {
        UsageWindow(
            usedPercent: percent,
            resetsMs: seconds.map { UInt64((now.timeIntervalSince1970 + $0) * 1000) })
    }

    // MARK: Usage

    func testUsageShowsBothLimits() {
        let usage = AgentUsage(agent: .claudeCode, fiveHour: window(49, resetsIn: 60), weekly: window(85, resetsIn: nil))
        let readings = UsageReading.readings(usage, now: now)
        XCTAssertEqual(readings.map(\.text), ["49%", "85%"])
        XCTAssertEqual(readings.map(\.level), [.low, .high])
    }

    func testALimitPastItsResetShowsNoNumber() {
        let usage = AgentUsage(agent: .codex, fiveHour: window(97, resetsIn: 0), weekly: window(50, resetsIn: 1))
        let readings = UsageReading.readings(usage, now: now)
        XCTAssertEqual(readings.map(\.text), ["–", "50%"])
        XCTAssertEqual(readings.map(\.level), [nil, .elevated])
    }

    func testALimitTheAgentDoesNotReportIsLeftOut() {
        let usage = AgentUsage(agent: .codex, fiveHour: nil, weekly: window(3, resetsIn: 1))
        XCTAssertEqual(UsageReading.readings(usage, now: now).map(\.short), ["W"])
    }

    func testTheResetSaysTheDayUnlessItIsToday() {
        let usage = AgentUsage(
            agent: .codex, fiveHour: window(1, resetsIn: 3_600), weekly: window(1, resetsIn: 3 * 86_400))
        let texts = UsageReading.readings(usage, now: now)
            .map { $0.resetText(now: now, calendar: utc, locale: Locale(identifier: "en_GB")) }
        XCTAssertEqual(texts, ["Resets at 23:13", "Resets on Friday at 22:13"])
    }

    // MARK: Editor height (as design/test/composer-size.test.mjs)

    func testTheEditorGrowsWithItsTextUpToAShareOfTheTranscript() {
        func height(_ content: CGFloat, _ transcript: CGFloat) -> CGFloat {
            ComposerSize.editorHeight(content: content, manual: nil, transcript: transcript)
        }
        XCTAssertEqual(height(16, 700), 38, "one line")
        XCTAssertEqual(height(120, 700), 120)
        XCTAssertEqual(height(900, 700), 210, "30%")
        XCTAssertEqual(height(900, 280), 94, "small window")
        XCTAssertEqual(height(900, 2_000), 320, "tall window")
        XCTAssertEqual(height(900, 100), 38, "no room")
    }

    func testADraggedEditorLeavesRoomForTheTranscript() {
        func height(_ manual: CGFloat) -> CGFloat {
            ComposerSize.editorHeight(content: 16, manual: manual, transcript: 700)
        }
        XCTAssertEqual(height(400), 400, "past the growing limit")
        XCTAssertEqual(height(690), 700 - AitvarasTokens.Composer.transcriptReserve)
        XCTAssertEqual(height(-20), 38)
    }

    // MARK: Room

    /// Nothing in the row shrinks; it folds instead.
    func testTheRowFoldsWhenItHasNoRoom() {
        _ = NSApplication.shared
        func fold(at width: CGFloat) -> ComposerFold? {
            var shown: ComposerFold?
            let row = ComposerControls {
                Chip(text: "This Mac", symbol: "laptopcomputer")
                Chip(text: "Claude Code", symbol: "cloud")
            } meters: { fold in
                Color.clear
                    .frame(width: fold == .full ? 160 : 64, height: 20)
                    .onAppear { shown = fold }
            }
            let host = NSHostingView(rootView: row.frame(width: width, height: 40))
            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: width, height: 40), styleMask: [.borderless],
                backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            return shown
        }
        XCTAssertEqual(fold(at: 600), .full)
        XCTAssertEqual(fold(at: 320), .compactUsage)
        XCTAssertEqual(fold(at: 180), .compactChips)
    }
}
