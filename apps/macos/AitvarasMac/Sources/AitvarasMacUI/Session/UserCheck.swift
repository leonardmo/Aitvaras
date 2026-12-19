import Foundation
import LocalAuthentication

/// The system's check that it's the user who says yes: Touch ID, or the
/// password. Asked before this Mac pairs with a device and before it lets
/// one in (devices-and-sync.md, "Adding a device"); nothing is remembered
/// between two questions.
public protocol UserCheck: Sendable {
    /// `reason` continues "Aitvaras is trying to …".
    func confirm(_ reason: String) async -> UserCheckResult
}

public enum UserCheckResult: Equatable, Sendable {
    case confirmed
    /// The user closed the question: nothing to explain.
    case cancelled
    /// The Mac can't ask, or the user didn't pass.
    case failed(String)
}

public struct SystemUserCheck: UserCheck {
    public init() {}

    public func confirm(_ reason: String) async -> UserCheckResult {
        // A new context each time: an earlier answer never counts.
        let context = LAContext()
        do {
            let passed = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
            return passed ? .confirmed : .cancelled
        } catch {
            return Self.result(of: error)
        }
    }

    static func result(of error: Error) -> UserCheckResult {
        switch (error as? LAError)?.code {
        case .userCancel, .appCancel, .systemCancel:
            .cancelled
        case .passcodeNotSet:
            .failed("Set a password for your account on this Mac first. Aitvaras asks for it before it adds a device.")
        case .authenticationFailed:
            .failed("That wasn't confirmed, so nothing changed.")
        default:
            .failed("This Mac couldn't ask for Touch ID or your password: \(error.localizedDescription)")
        }
    }
}

#if DEBUG
/// Answers for the user in an isolated test profile. Debug builds only, and
/// only with `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1`.
struct FakeUserCheck: UserCheck {
    let answer: UserCheckResult

    func confirm(_ reason: String) async -> UserCheckResult { answer }

    /// `AITVARAS_FAKE_USER_CHECK`: `confirm` or `cancel`.
    init?(environment: [String: String]) {
        guard environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] == "1" else { return nil }
        switch environment["AITVARAS_FAKE_USER_CHECK"] {
        case "confirm": answer = .confirmed
        case "cancel": answer = .cancelled
        default: return nil
        }
    }
}
#endif

extension SystemUserCheck {
    /// The system's check, except where a test profile of a debug build asks
    /// for a fake one.
    static func forApp(environment: [String: String] = ProcessInfo.processInfo.environment) -> UserCheck {
        #if DEBUG
        if let fake = FakeUserCheck(environment: environment) { return fake }
        #endif
        return SystemUserCheck()
    }
}
