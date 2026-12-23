import XCTest
@testable import AitvarasMacUI

/// The handover card's buttons (#441): they go off while an answer is
/// under way, so a double click sends one answer.
@MainActor
final class OneAtATimeTests: XCTestCase {
    /// An answer that stays under way until the test lets it go.
    @MainActor
    private final class Answer {
        var sent = 0
        var release: CheckedContinuation<Void, Never>?

        func send() async {
            sent += 1
            await withCheckedContinuation { release = $0 }
        }

        func arrive() {
            release?.resume()
            release = nil
        }
    }

    private func until(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(condition())
    }

    func testASecondClickWhileTheFirstIsUnderWayDoesNothing() async throws {
        let gate = OneAtATime()
        let answer = Answer()
        gate.run { await answer.send() }
        XCTAssertTrue(gate.busy, "off at once, before the answer has left")
        gate.run { await answer.send() }
        try await until { answer.release != nil }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(answer.sent, 1)
        XCTAssertTrue(gate.busy)

        answer.arrive()
        try await until { !gate.busy }
        gate.run { await answer.send() }
        try await until { answer.sent == 2 }
        answer.arrive()
    }
}
