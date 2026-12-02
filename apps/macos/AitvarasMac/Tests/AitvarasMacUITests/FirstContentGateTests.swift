import XCTest
@testable import AitvarasMacUI

/// The window waits for every screen's first content, but never longer than
/// the limit.
@MainActor
final class FirstContentGateTests: XCTestCase {
    private enum Screen { case one, two }

    func testOpensWhenEveryScreenHasLoaded() async {
        let gate = FirstContentGate<Screen>([.one, .two])
        let waiting = Task { await gate.wait(within: .seconds(30)) }
        gate.markLoaded(.one)
        gate.markLoaded(.one) // a second batch changes nothing
        gate.markLoaded(.two)
        let loaded = await waiting.value
        XCTAssertTrue(loaded)
    }

    func testOpensAfterTheLimitWhenAScreenNeverLoads() async {
        let gate = FirstContentGate<Screen>([.one, .two])
        gate.markLoaded(.one)
        let start = ContinuousClock.now
        let loaded = await gate.wait(within: .milliseconds(100))
        XCTAssertFalse(loaded, "the window opens without the missing screen")
        XCTAssertLessThan(ContinuousClock.now - start, .seconds(5))
    }

    func testReturnsAtOnceWhenAlreadyLoaded() async {
        let gate = FirstContentGate<Screen>([.one])
        gate.markLoaded(.one)
        let loaded = await gate.wait(within: .seconds(30))
        XCTAssertTrue(loaded)
    }

    func testALateScreenAfterTheLimitIsHarmless() async {
        let gate = FirstContentGate<Screen>([.one])
        _ = await gate.wait(within: .milliseconds(10))
        gate.markLoaded(.one)
        XCTAssertTrue(gate.isOpen)
    }
}
