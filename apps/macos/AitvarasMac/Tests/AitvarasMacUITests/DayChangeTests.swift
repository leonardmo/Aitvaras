import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Midnight in the activity list.
@MainActor
final class DayChangeTests: XCTestCase {
    /// macOS sends the signal on a background thread. Handled there, it ended
    /// the whole app.
    func testTheDayChangesOnABackgroundThread() async throws {
        let harness = ListHarness()
        let written = Date(timeIntervalSince1970: TimeInterval(row(1).createdMs) / 1000)
        var now = written
        harness.controller.now = { now }
        harness.apply([.reset(rows: rows(1...50), total: 50, newer: 0)])
        XCTAssertEqual(title(in: harness), "Today")

        // Scrolled a little, with the title still on screen: nothing moves.
        harness.userScroll(toTop: 10)
        now = try XCTUnwrap(Calendar.current.date(byAdding: .day, value: 1, to: written))
        await system(.NSCalendarDayChanged)
        await until("Yesterday", in: harness)
        XCTAssertEqual(harness.viewport.minY, 10)
    }

    func testAnotherTimeZoneHasOtherDays() async throws {
        let before = NSTimeZone.default
        defer { NSTimeZone.default = before }
        NSTimeZone.default = try XCTUnwrap(TimeZone(identifier: "Europe/Berlin"))
        let harness = ListHarness()
        // Half past midnight in Berlin, half past eight in Tokyo. The entry is
        // an hour older: from the day before, and from the same day.
        let written = Date(timeIntervalSince1970: TimeInterval(row(1).createdMs) / 1000)
        let midnight = Calendar.current.startOfDay(for: written)
        harness.controller.now = { midnight.addingTimeInterval(1800) }
        var entry = row(1)
        entry.createdMs = UInt64(midnight.addingTimeInterval(-1800).timeIntervalSince1970 * 1000)
        harness.apply([.reset(rows: [entry], total: 1, newer: 0)])
        XCTAssertEqual(title(in: harness), "Yesterday")

        NSTimeZone.default = try XCTUnwrap(TimeZone(identifier: "Asia/Tokyo"))
        await system(.NSSystemTimeZoneDidChange)
        await until("Today", in: harness)
    }

    private func system(_ name: Notification.Name) async {
        await Task.detached {
            XCTAssertFalse(Thread.isMainThread)
            NotificationCenter.default.post(name: name, object: nil)
        }.value
    }

    private func until(_ words: String, in harness: ListHarness) async {
        let changed = XCTNSPredicateExpectation(
            predicate: NSPredicate { _, _ in MainActor.assumeIsolated { self.title(in: harness) == words } },
            object: nil)
        await fulfillment(of: [changed], timeout: 10)
    }

    private func title(in harness: ListHarness) -> String? {
        (harness.table.view(atColumn: 0, row: 0, makeIfNecessary: true) as? ActivityDayView)?.words
    }
}
