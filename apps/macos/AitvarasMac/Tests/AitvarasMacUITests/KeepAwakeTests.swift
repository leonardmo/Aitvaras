import IOKit.pwr_mgt
import XCTest
@testable import AitvarasMacUI

/// "Keep this Mac awake until it continues" holds one power assertion and
/// releases it; repeated calls change nothing.
@MainActor
final class KeepAwakeTests: XCTestCase {
    func testHoldsOneAssertionAndReleasesIt() {
        let keepAwake = KeepAwake()
        let before = ownAssertions()
        keepAwake.set(true)
        keepAwake.set(true)
        XCTAssertTrue(keepAwake.isHeld)
        XCTAssertEqual(ownAssertions(), before + 1)
        keepAwake.set(false)
        keepAwake.set(false)
        XCTAssertFalse(keepAwake.isHeld)
        XCTAssertEqual(ownAssertions(), before)
    }

    /// This process's idle-sleep assertions.
    private func ownAssertions() -> Int {
        var byProcess: Unmanaged<CFDictionary>?
        guard IOPMCopyAssertionsByProcess(&byProcess) == kIOReturnSuccess,
              let all = byProcess?.takeRetainedValue() as? [NSNumber: [[String: Any]]]
        else { return 0 }
        let mine = all[NSNumber(value: getpid())] ?? []
        return mine.filter {
            $0[kIOPMAssertionTypeKey] as? String == kIOPMAssertionTypePreventUserIdleSystemSleep
        }.count
    }
}
