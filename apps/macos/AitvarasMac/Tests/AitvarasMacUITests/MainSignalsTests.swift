import XCTest
@testable import AitvarasMacUI

@MainActor
final class MainSignalsTests: XCTestCase {
    private let signal = Notification.Name("AitvarasMainSignalsTests")

    /// Scrolling relies on it: the list is right before the next line runs.
    func testOneFromTheMainThreadIsHeardAtOnce() {
        let signals = MainSignals()
        let sender = NSObject()
        var heard = 0
        signals.hear(signal, from: sender) { heard += 1 }
        NotificationCenter.default.post(name: signal, object: sender)
        XCTAssertEqual(heard, 1)
        NotificationCenter.default.post(name: signal, object: NSObject())
        XCTAssertEqual(heard, 1, "another sender's")
    }

    func testOneFromAnotherThreadIsHeardOnTheMainOne() async {
        let signals = MainSignals()
        let heard = expectation(description: "heard")
        signals.hear(signal) {
            XCTAssertTrue(Thread.isMainThread)
            heard.fulfill()
        }
        await Task.detached { [signal] in
            XCTAssertFalse(Thread.isMainThread)
            NotificationCenter.default.post(name: signal, object: nil)
        }.value
        await fulfillment(of: [heard], timeout: 10)
    }

    func testNothingIsHeardAfterItWentAway() {
        var heard = 0
        var signals: MainSignals? = MainSignals()
        signals?.hear(signal) { heard += 1 }
        signals = nil
        NotificationCenter.default.post(name: signal, object: nil)
        XCTAssertEqual(heard, 0)
    }
}
