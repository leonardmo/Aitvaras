import Foundation
import IOKit.pwr_mgt

/// "Keep this Mac awake until it continues" (chat.md, "Usage limits"): a
/// plain power assertion against idle sleep, held while any chat on this
/// Mac asks for it. It never wakes a sleeping Mac and doesn't stop sleep
/// with the lid closed on battery (that is #199).
@MainActor
final class KeepAwake {
    private var assertion: IOPMAssertionID?

    var isHeld: Bool { assertion != nil }

    /// Holds or releases the assertion; repeated calls change nothing.
    func set(_ wanted: Bool) {
        if wanted, assertion == nil {
            var id = IOPMAssertionID(0)
            let result = IOPMAssertionCreateWithName(
                kIOPMAssertionTypePreventUserIdleSystemSleep as CFString,
                IOPMAssertionLevel(kIOPMAssertionLevelOn),
                "Aitvaras keeps this Mac awake until a chat continues after its usage limit" as CFString,
                &id)
            if result == kIOReturnSuccess { assertion = id }
        } else if !wanted, let id = assertion {
            IOPMAssertionRelease(id)
            assertion = nil
        }
    }
}
