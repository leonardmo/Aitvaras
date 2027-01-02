import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// A local model's context and speed, from the first second on.
@MainActor
final class LocalFiguresTests: XCTestCase {
    private func gauge(_ used: UInt64?, of window: UInt64?) -> ContextGauge {
        ContextGauge(usedTokens: used, windowTokens: window, addedBytes: 0, canCompact: false, compactQueued: false)
    }

    func testTheContextInTokens() {
        XCTAssertTrue(Composer.contextNote(gauge(0, of: 128_000)).hasPrefix("0 of 128k tokens. Aitvaras added"))
        XCTAssertTrue(Composer.contextNote(gauge(64_000, of: 128_000)).hasPrefix("64k of 128k tokens."))
        XCTAssertTrue(Composer.contextNote(gauge(nil, of: 128_000)).hasPrefix("Aitvaras added"))
    }

    func testASpeedNobodyMeasuredYet() {
        XCTAssertEqual(SpeedPill.spoken(nil), "Speed: not measured yet")
        XCTAssertEqual(SpeedPill.spoken(1), "1 token per second")
        XCTAssertEqual(SpeedPill.spoken(42), "42 tokens per second")
    }
}
