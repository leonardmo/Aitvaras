import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// The scroll rule (docs/features/chat.md, "Following"), pixel-exact:
/// at the bottom the newest row is always fully visible; scrolled anywhere
/// else, nothing on screen moves by a single pixel.
@MainActor
final class ScrollRuleTests: XCTestCase {
    private let height = ActivityListController.rowHeight

    /// The core's tail window: new rows appended, the oldest trimmed.
    private func tail(_ harness: ListHarness, adding count: UInt64, total: inout UInt64) {
        let new = rows((total + 1)...(total + count))
        total += count
        let kept = UInt64(harness.controller.window.rows.count) + count
        var batch: [ActivityPatch] = [.append(rows: new)]
        let limit = UInt64(ActivityListController.tailRows)
        if kept > limit { batch.append(.trimFront(count: UInt32(kept - limit))) }
        batch.append(.counts(total: total, newer: 0))
        harness.apply(batch)
    }

    func testAtTheBottomTheNewestRowIsAlwaysVisible() {
        let harness = ListHarness()
        var total: UInt64 = 50
        harness.apply([.reset(rows: rows(1...50), total: 50, newer: 0)])
        XCTAssertTrue(harness.lastRowFullyVisible)

        for step in 1...1_000 {
            tail(harness, adding: step % 7 == 0 ? 5 : 1, total: &total)
            XCTAssertTrue(harness.lastRowFullyVisible, "step \(step)")
            XCTAssertTrue(harness.controller.state.isFollowing)
            if step % 100 == 0 {
                // Resizing never loses the bottom.
                harness.resize(height: step % 200 == 0 ? 300 : 650)
                XCTAssertTrue(harness.lastRowFullyVisible, "after resize at step \(step)")
            }
        }
        XCTAssertEqual(harness.controller.window.rows.last?.seq, total)
        XCTAssertEqual(harness.requests, [], "following never re-requests")
    }

    func testScrolledUpOneRowNothingMoves() {
        let harness = ListHarness()
        var total: UInt64 = 200
        harness.apply([.reset(rows: rows(1...200), total: 200, newer: 0)])
        let bottom = harness.viewport.minY

        // Scroll up by one row.
        harness.userScroll(toTop: bottom - height)
        XCTAssertFalse(harness.controller.state.isFollowing)
        guard case .around = harness.requests.last else {
            return XCTFail("leaving the bottom should move the core's window: \(harness.requests)")
        }
        let anchor = harness.firstVisibleSeq!
        let position = harness.position(of: anchor)!
        let top = harness.viewport.minY

        // The core now answers in "around" mode: new rows extend the window
        // below the viewport until its limit, then only the counts change.
        for step in 1...1_000 {
            let new = rows((total + 1)...(total + 1))
            total += 1
            harness.apply(
                step <= 400
                    ? [.append(rows: new), .counts(total: total, newer: 0)]
                    : [.counts(total: total, newer: UInt64(step - 400))])
            XCTAssertEqual(harness.position(of: anchor), position, "step \(step)")
            XCTAssertEqual(harness.viewport.minY, top, "step \(step)")
            if step % 250 == 0 {
                harness.resize(height: step % 500 == 0 ? 320 : 600)
                XCTAssertEqual(harness.position(of: anchor), position, "resize at \(step)")
            }
        }
        XCTAssertFalse(harness.controller.state.isFollowing)
        XCTAssertEqual(harness.controller.state.newer, 600)
    }

    func testRowsAddedOrRemovedAboveDoNotMoveTheViewport() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(1_001...1_400), total: 5_000, newer: 3_600)])
        harness.userScroll(toTop: 150 * height + 13) // mid-row offset
        let anchor = harness.firstVisibleSeq!
        let position = harness.position(of: anchor)!

        harness.apply([.prepend(rows: rows(501...1_000))])
        XCTAssertEqual(harness.position(of: anchor), position)
        harness.apply([.trimFront(count: 600), .trimBack(count: 100)])
        XCTAssertEqual(harness.position(of: anchor), position)
        // Now 1101...1300; rows arrive below and the window grows down.
        harness.apply([.append(rows: rows(1_301...1_500))])
        XCTAssertEqual(harness.position(of: anchor), position)
        XCTAssertEqual(harness.controller.window.rows.first?.seq, 1_101)
    }

    func testReturningToTheBottomFollowsAgain() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(1...200), total: 200, newer: 0)])
        let bottom = harness.viewport.minY
        harness.userScroll(toTop: bottom - 5 * height)
        XCTAssertFalse(harness.controller.state.isFollowing)

        harness.userScroll(toTop: bottom)
        XCTAssertTrue(harness.controller.state.isFollowing)
        XCTAssertEqual(harness.requests.last, .tail(rows: ActivityListController.tailRows))
    }

    func testAtTheBottomOfAnOldWindowItDoesNotFollow() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(1...200), total: 200, newer: 0)])
        harness.userScroll(toTop: 0)
        // Scrolled back while the log grew: the window ends before the log.
        harness.apply([.counts(total: 10_000, newer: 9_800)])
        harness.userScroll(toTop: harness.table.frame.height - harness.viewport.height)
        XCTAssertFalse(harness.controller.state.isFollowing)
        // It asks for the next part of the log instead.
        guard case .around(let seq, _, _) = harness.requests.last else {
            return XCTFail("\(harness.requests)")
        }
        XCTAssertGreaterThan(seq, 100)
    }

    func testJumpToLatest() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(1...200), total: 200, newer: 0)])
        harness.userScroll(toTop: 0)
        harness.apply([.counts(total: 260, newer: 60)])
        XCTAssertEqual(harness.controller.state.newer, 60)

        harness.controller.jumpToLatest()
        XCTAssertTrue(harness.controller.state.isFollowing)
        XCTAssertEqual(harness.requests.last, .tail(rows: ActivityListController.tailRows))
        // The core's answer: the tail.
        harness.apply([.reset(rows: rows(61...260), total: 260, newer: 0)])
        XCTAssertTrue(harness.lastRowFullyVisible)
    }

    func testRevealLoadsAndCentersAnEntry() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(9_801...10_000), total: 10_000, newer: 0)])
        harness.controller.reveal(42)
        XCTAssertFalse(harness.controller.state.isFollowing)
        guard case .around(42, _, _) = harness.requests.last else {
            return XCTFail("\(harness.requests)")
        }
        harness.apply([.reset(rows: rows(1...342), total: 10_000, newer: 9_658)])
        let position = harness.position(of: 42)!
        XCTAssertEqual(position + height / 2, harness.viewport.height / 2, accuracy: 0.5)
        XCTAssertEqual(harness.controller.highlighted, 42)
    }

    func testResizeWhileScrolledBackKeepsTheTopRow() {
        let harness = ListHarness()
        harness.apply([.reset(rows: rows(1...400), total: 400, newer: 0)])
        harness.userScroll(toTop: 100 * height + 7)
        let anchor = harness.firstVisibleSeq!
        let position = harness.position(of: anchor)!
        for height in stride(from: 300.0, through: 900.0, by: 37.0) {
            harness.resize(height: height)
            XCTAssertEqual(harness.position(of: anchor), position, "height \(height)")
        }
        XCTAssertFalse(harness.controller.state.isFollowing)
    }

    // MARK: Timing (the Mac job; budgets are generous for debug builds)

    func testStreamingCost() {
        let harness = ListHarness()
        var total: UInt64 = 0
        harness.apply([.reset(rows: [], total: 0, newer: 0)])
        measure {
            for _ in 0..<500 { tail(harness, adding: 1, total: &total) }
        }
    }

    func testLargeResetCost() {
        let harness = ListHarness()
        let window = rows(1...2_000)
        measure {
            harness.apply([.reset(rows: window, total: 100_000, newer: 98_000)])
        }
    }
}
