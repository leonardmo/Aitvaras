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

    private func window(_ percent: UInt8, resetsIn seconds: Double?, length: UInt64? = 18_000_000) -> UsageLimitView {
        let weekly = length == 604_800_000
        return UsageLimitView(
            id: weekly ? "week" : "5h", title: weekly ? "Week" : "5 hours", short: weekly ? "W" : "5h", model: nil,
            wholeAccount: true, usedPercent: percent,
            resetsMs: seconds.map { UInt64((now.timeIntervalSince1970 + $0) * 1000) }, lengthMs: length)
    }

    // MARK: Usage

    func testUsageShowsBothLimits() {
        let readings = UsageReading.readings(
            [window(49, resetsIn: 60), window(85, resetsIn: nil, length: week)], now: now)
        XCTAssertEqual(readings.map(\.text), ["49%", "85%"])
        XCTAssertEqual(readings.map(\.level), [.low, .high])
    }

    func testALimitPastItsResetShowsNoNumber() {
        let readings = UsageReading.readings(
            [window(97, resetsIn: 0), window(50, resetsIn: 1, length: week)], now: now)
        XCTAssertEqual(readings.map(\.text), ["–", "50%"])
        XCTAssertEqual(readings.map(\.level), [nil, .elevated])
    }

    func testALimitTheAgentDoesNotReportIsLeftOut() {
        let usage = AgentUsage(agent: .codex, limits: [window(3, resetsIn: 1, length: week)])
        XCTAssertEqual(UsageReading.capsule(usage, now: now).map(\.short), ["W"])
        XCTAssertEqual(UsageReading.capsule(AgentUsage(agent: .codex, limits: []), now: now), [])
    }

    /// The details have every limit, the capsule the chosen model's own.
    func testTheCapsuleHasOnlyTheChosenModelsOwnLimit() {
        func own(_ id: String, _ name: String, _ percent: UInt8) -> UsageLimitView {
            UsageLimitView(
                id: id, title: name, short: name, model: name, wholeAccount: false, usedPercent: percent,
                resetsMs: nil, lengthMs: nil)
        }
        let usage = AgentUsage(agent: .claudeCode, limits: [
            window(3, resetsIn: 1), window(4, resetsIn: 1, length: week), own("1", "Opus", 88), own("2", "Sonnet", 9),
        ])
        XCTAssertEqual(
            UsageReading.capsule(usage, model: ["claude-opus-5-6", "Opus 5.6"], now: now).map(\.short),
            ["5h", "W", "Opus"])
        XCTAssertEqual(UsageReading.capsule(usage, now: now).map(\.short), ["5h", "W"])
        XCTAssertEqual(UsageReading.readings(usage.limits, now: now).map(\.name), ["5 hours", "Week", "Opus", "Sonnet"])
    }

    private let week: UInt64 = 604_800_000

    func testTheResetSaysTheDayUnlessItIsToday() {
        let texts = UsageReading.readings(
            [window(1, resetsIn: 3_600), window(1, resetsIn: 3 * 86_400, length: week)], now: now)
            .map { $0.resetText(now: now, calendar: utc, locale: Locale(identifier: "en_GB")) }
        XCTAssertEqual(texts, ["Resets at 23:13", "Resets on Friday at 22:13"])
    }

    /// A 5-hour window's reading with `passed` hours behind it.
    private func fiveHours(_ percent: UInt8, passed: Double) -> UsageReading {
        let window = window(percent, resetsIn: (5 - passed) * 3_600, length: 5 * 3_600_000)
        return UsageReading.readings([window], now: now)[0]
    }

    private func pace(_ reading: UsageReading, at time: Date? = nil) -> String? {
        reading.paceText(now: time ?? now, calendar: utc, locale: Locale(identifier: "en_GB"))
    }

    func testThePaceMarkSitsAtTheTimeThatPassed() throws {
        XCTAssertEqual(try XCTUnwrap(fiveHours(10, passed: 2).elapsed(now: now)), 0.4, accuracy: 0.001)
        let week = window(10, resetsIn: 4 * 86_400, length: 7 * 86_400_000)
        let reading = UsageReading.readings([week], now: now)[0]
        XCTAssertEqual(try XCTUnwrap(reading.elapsed(now: now)), 3.0 / 7, accuracy: 0.001)
        // It moves on while the same numbers are shown.
        XCTAssertEqual(
            try XCTUnwrap(fiveHours(10, passed: 2).elapsed(now: now.addingTimeInterval(3_600))), 0.6, accuracy: 0.001)
    }

    func testNoPaceWithoutAResetTimeToComeAndALength() {
        let windows = [
            window(90, resetsIn: nil, length: 18_000_000), window(90, resetsIn: 3_600, length: nil),
            window(90, resetsIn: 3_600, length: 0), window(90, resetsIn: 0, length: 18_000_000),
            window(90, resetsIn: -60, length: 18_000_000),
        ]
        for window in windows {
            let reading = UsageReading.readings([window], now: now)[0]
            XCTAssertNil(reading.elapsed(now: now), "\(window)")
            XCTAssertNil(pace(reading), "\(window)")
        }
    }

    func testAWindowThatJustStartedHasAMarkButNoEstimate() throws {
        XCTAssertEqual(fiveHours(30, passed: 0).elapsed(now: now), 0)
        XCTAssertNil(pace(fiveHours(30, passed: 0)))
        XCTAssertNil(pace(fiveHours(30, passed: 0.49)))
        XCTAssertNotNil(pace(fiveHours(30, passed: 0.51)))
        // A reset a little too far off (the clocks differ) is the start.
        XCTAssertEqual(fiveHours(30, passed: -0.1).elapsed(now: now), 0)
    }

    func testOnPaceOrBehindItSaysNothing() {
        XCTAssertNil(pace(fiveHours(40, passed: 2)), "exactly on pace")
        XCTAssertNil(pace(fiveHours(39, passed: 2)))
        XCTAssertNil(pace(fiveHours(0, passed: 2)))
    }

    func testAheadOfPaceSaysWhenItRunsOut() throws {
        // 80 % in 2 hours: the rest lasts 30 minutes, from 22:13:20.
        let ahead = fiveHours(80, passed: 2)
        let runsOut = try XCTUnwrap(ahead.runsOut(now: now))
        XCTAssertEqual(runsOut.timeIntervalSince(now), 1_800, accuracy: 1)
        XCTAssertEqual(pace(ahead), "Ahead of pace: at this rate the limit is reached at about 22:40")
        // After midnight: with the day, to the hour.
        XCTAssertEqual(
            pace(fiveHours(50, passed: 2)), "Ahead of pace: at this rate the limit is reached on Wednesday at about 0:00")
        // Never a time that has already passed.
        XCTAssertEqual(
            pace(fiveHours(99, passed: 2)), "Ahead of pace: at this rate the limit is reached at about 22:14")
    }

    func testALimitAlreadyReachedHasNoEstimate() {
        let reached = fiveHours(100, passed: 2)
        XCTAssertNotNil(reached.elapsed(now: now))
        XCTAssertNil(pace(reached))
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

    /// The effort goes first, then the account's name. Then long names give
    /// way before the usage folds, no further than `composer.nameMin`, and a
    /// drag one way passes each step once.
    func testLongNamesAreShortenedBeforeTheUsageFolds() {
        _ = NSApplication.shared
        final class Seen { var fold: ComposerFold?; var name: CGFloat = 0; var row: CGFloat = 0 }
        let seen = Seen()
        func row(_ width: CGFloat) -> some View {
            ComposerControls {
                EmptyView()
            } chips: {
                Chip(text: "Studio computer upstairs with a long name", symbol: "server.rack", shortens: true)
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { seen.name = $0 }
                Chip(text: "Long coding model", symbol: "cloud", detail: "Medium", account: "Work", detailGives: true, shortens: true)
            } meters: { fold in
                Color.clear
                    .frame(width: fold.hasWholeUsage ? 160 : 64, height: 20)
                    .onAppear { seen.fold = fold }
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { seen.row = $0 }
            .frame(width: width, height: 40)
        }
        let host = NSHostingView(rootView: row(900))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 900, height: 40), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        func show(_ width: CGFloat) {
            host.rootView = row(width)
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        show(900)
        let whole = seen.name
        var folds: [ComposerFold] = []
        var shortest = whole
        for width in stride(from: CGFloat(900), through: 180, by: -8) {
            show(width)
            XCTAssertEqual(seen.row, width, accuracy: 0.5, "no wider than there is room")
            if let fold = seen.fold, folds.last != fold { folds.append(fold) }
            if seen.fold == .noAccount { shortest = min(shortest, seen.name) }
        }
        XCTAssertEqual(folds, ComposerFold.allCases, "each step once")
        XCTAssertLessThan(shortest, whole - 100, "the name was shortened while the usage was still whole")
        XCTAssertGreaterThanOrEqual(shortest, AitvarasTokens.Composer.nameMin)
        for width in stride(from: CGFloat(180), through: 900, by: 8) {
            show(width)
            if let fold = seen.fold, folds.last != fold { folds.append(fold) }
        }
        XCTAssertEqual(folds, ComposerFold.allCases + ComposerFold.allCases.reversed().dropFirst())
        XCTAssertEqual(seen.name, whole, accuracy: 0.5)
    }

    /// Two names that can give a different amount: what is missing is shared
    /// so that the row is never wider than its room, and the usage stays at
    /// its trailing edge.
    func testTwoLongNamesNeverMakeTheRowTooWide() {
        _ = NSApplication.shared
        final class Seen { var row = CGRect.zero; var usage = CGRect.zero }
        let seen = Seen()
        func row(_ width: CGFloat) -> some View {
            ComposerControls {
                Color.clear.frame(width: 24, height: 20)
            } chips: {
                Chip(text: "Studio computer", symbol: "laptopcomputer", opensMenu: true, shortens: true)
                Chip(text: "Long coding model", symbol: "cloud", opensMenu: true, detail: "High", shortens: true)
                Chip(text: "Auto", symbol: "sparkle", opensMenu: true)
            } meters: { fold in
                Color.clear.frame(width: fold.hasWholeUsage ? 164 : 64, height: 20)
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { seen.usage = $0 }
            }
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { seen.row = $0 }
            .frame(width: width, height: 40)
        }
        let host = NSHostingView(rootView: row(700))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 40), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        for width in stride(from: CGFloat(700), through: 420, by: -8) {
            host.rootView = row(width)
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
            XCTAssertEqual(seen.row.width, width, accuracy: 0.5)
            XCTAssertEqual(seen.usage.maxX, seen.row.maxX, accuracy: 0.5, "at \(width)")
        }
    }

    /// Nothing else in the row shrinks; it folds instead.
    func testTheRowFoldsWhenItHasNoRoom() {
        _ = NSApplication.shared
        func fold(at width: CGFloat) -> ComposerFold? {
            var shown: ComposerFold?
            let row = ComposerControls {
                EmptyView()
            } chips: {
                Chip(text: "This Mac", symbol: "laptopcomputer")
                Chip(text: "Claude Code", symbol: "cloud")
            } meters: { fold in
                Color.clear
                    .frame(width: fold.hasWholeUsage ? 160 : 64, height: 20)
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
        XCTAssertEqual(fold(at: 180), .compactChips, "the chips are one pill of icons (L4)")
    }
}
