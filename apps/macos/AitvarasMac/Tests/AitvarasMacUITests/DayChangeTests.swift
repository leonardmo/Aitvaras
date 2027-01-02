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
        await Task.detached {
            XCTAssertFalse(Thread.isMainThread)
            NotificationCenter.default.post(name: .NSCalendarDayChanged, object: nil)
        }.value

        let changed = XCTNSPredicateExpectation(
            predicate: NSPredicate { _, _ in MainActor.assumeIsolated { self.title(in: harness) == "Yesterday" } },
            object: nil)
        await fulfillment(of: [changed], timeout: 10)
        XCTAssertEqual(harness.viewport.minY, 10)
    }

    private func title(in harness: ListHarness) -> String? {
        (harness.table.view(atColumn: 0, row: 0, makeIfNecessary: true) as? ActivityDayView)?.words
    }
}
