import Foundation

/// What the update section shows (D32, #148).
public enum UpdateState: Equatable, Sendable {
    /// This build can't update itself (no update key or feed).
    case unsupported(String)
    /// The user keeps this version: no checks, no installs.
    case pinned
    /// Not checked yet.
    case idle
    case checking
    case upToDate
    /// A verified feed offers this newer version.
    case available(String)
    /// The approved version is downloading, being checked or installed.
    case installing(String)
    /// "Update on its own": this version is downloading and being checked.
    case downloading(String)
    /// It passed every check and installs when the user quits the app.
    case ready(String)
    case failed(String)
}

/// The update's own rules, apart from Sparkle so they can be tested
/// alone. Sparkle verifies the feed's and the archive's signatures and
/// offers only newer versions; the gate decides whether an offer may
/// install: only the exact version the user approved (through the
/// policy's card), and never while the device is pinned.
public struct UpdateGate: Equatable, Sendable {
    public private(set) var pinned = false
    /// The version the user approved, until it installs or fails.
    public private(set) var approved: String?

    public init(pinned: Bool = false) {
        self.pinned = pinned
    }

    public mutating func setPinned(_ on: Bool) {
        pinned = on
        if on { approved = nil }
    }

    /// The user approved installing `version`. Refused while pinned.
    public mutating func approve(_ version: String) -> Bool {
        guard !pinned, !version.isEmpty else { return false }
        approved = version
        return true
    }

    /// Whether Sparkle's offer of `version` may download and install.
    /// A different version (the feed changed since the approval) needs a
    /// new approval.
    public func mayInstall(_ version: String) -> Bool {
        !pinned && approved != nil && approved == version
    }

    public mutating func finish() {
        approved = nil
    }
}

/// How this build updates, from its Info.plist.
public enum UpdateConfig {
    /// Why a build can't update itself, or nil when it can.
    public static func problem(in info: [String: Any]) -> String? {
        let key = (info["SUPublicEDKey"] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
        guard let raw = Data(base64Encoded: key), raw.count == 32 else {
            return "This build has no update key, so it can't update itself."
        }
        guard let feed = (info["SUFeedURL"] as? String).flatMap(URL.init(string:)),
              feed.scheme == "https"
        else { return "This build has no update feed." }
        // Each one closes a way around the signature (feed signed, archive
        // checked before it is unpacked, no package installers, no key
        // rotation by code signing alone).
        for (name, wanted) in Self.required where (info[name] as? Bool) != wanted {
            return "This build's update settings are incomplete (\(name))."
        }
        // The feed's signature is required always: 0, not absent.
        guard (info[Self.feedAlwaysSigned] as? NSNumber)?.doubleValue == 0 else {
            return "This build's update settings are incomplete (\(Self.feedAlwaysSigned))."
        }
        return nil
    }

    /// 0 in every update-capable build, next to ``required``.
    public static let feedAlwaysSigned = "SUSignedFeedFailureExpirationInterval"

    /// The Info.plist values every update-capable build has.
    public static let required: [(String, Bool)] = [
        ("SURequireSignedFeed", true),
        ("SURequireFeedBundleIdentifier", true),
        ("SUVerifyUpdateBeforeExtraction", true),
        ("SUAllowsKeyRotationBeforeExtraction", false),
        ("SUAllowsPackageUpdates", false),
        ("SUAllowsAutomaticUpdates", false),
    ]
}
