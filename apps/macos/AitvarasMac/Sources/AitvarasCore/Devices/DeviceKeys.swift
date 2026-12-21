import Foundation
import Security

/// Whether reading the Keychain will make macOS ask the user first.
public enum KeychainAccess: Equatable, Sendable {
    /// Readable without a question, or nothing stored yet.
    case ready
    /// macOS asks for the login password before this build may read it:
    /// after an update of a self-signed build, whose new code macOS
    /// doesn't recognize until the user allows it (D32).
    case macOSWillAsk
}

/// A key store that can tell, without asking the user, whether its first
/// read will make macOS ask. `AppSession` explains the question first.
public protocol KeyAccessCheck: AnyObject, Sendable {
    func access() -> KeychainAccess
    /// Why the last read of the stored item failed (refused, cancelled,
    /// unreadable), or nil: the item is still there, only not read.
    var readFailure: String? { get }
    /// Forgets `readFailure` when a new attempt starts, so an old one is
    /// never shown for a later failure.
    func clearReadFailure()
}

/// The two Keychain calls `KeychainKeyStore` makes; tests use a fake.
public protocol KeychainBackend: Sendable {
    /// The item's data. `interactive` false makes macOS refuse instead of
    /// asking the user.
    func read(service: String, account: String, interactive: Bool) -> (OSStatus, Data?)
    /// Writes the item, replacing it when `exists`.
    func write(service: String, account: String, value: Data, exists: Bool) -> OSStatus
}

/// Everything the Mac app keeps in the Keychain (D9, secrets only in the OS
/// secret store), as one item per state directory (`account`), so an
/// isolated profile gets its own and never touches the real one.
///
/// One item, because a self-signed build asks for the login password once
/// per item after each update (D32). The item is read once and then kept in
/// memory. A read that fails throws and is never taken for "nothing stored":
/// the core would make a new device key, and every paired device would lose
/// this Mac.
public final class KeychainKeyStore: DeviceKeyStore, KeyAccessCheck, @unchecked Sendable {
    private let service: String
    private let account: String
    private let backend: KeychainBackend
    private let lock = NSLock()
    /// The item's values once read; nil before.
    private var cache: [String: Data]?
    private var exists = false
    private var failure: String?

    public init(
        service: String = "app.aitvaras.next.device", account: String,
        backend: KeychainBackend = SystemKeychain()
    ) {
        self.service = service
        self.account = account
        self.backend = backend
    }

    public var readFailure: String? { lock.withLock { failure } }

    public func clearReadFailure() { lock.withLock { failure = nil } }

    public func access() -> KeychainAccess {
        lock.withLock {
            if cache != nil { return .ready }
            let (status, _) = backend.read(service: service, account: account, interactive: false)
            switch status {
            case errSecInteractionNotAllowed, errSecAuthFailed: return .macOSWillAsk
            default: return .ready
            }
        }
    }

    public func load(name: String) throws -> Data? {
        try lock.withLock { try values()[name] }
    }

    public func store(name: String, value: Data) throws {
        try lock.withLock {
            var next = try values()
            next[name] = value
            let data = try PropertyListEncoder().encode(next)
            let status = backend.write(service: service, account: account, value: data, exists: exists)
            guard status == errSecSuccess else {
                throw KeyStoreError.Unavailable(message: Self.describe(status))
            }
            cache = next
            exists = true
        }
    }

    /// The item's values, read on first use. Call with `lock` held.
    private func values() throws -> [String: Data] {
        if let cache { return cache }
        let (status, data) = backend.read(service: service, account: account, interactive: true)
        switch status {
        case errSecSuccess:
            guard let data, let values = try? PropertyListDecoder().decode([String: Data].self, from: data) else {
                let message = "The Keychain item with this Mac's device key can't be read."
                failure = message
                throw KeyStoreError.Unavailable(message: message)
            }
            cache = values
            exists = true
            failure = nil
            return values
        case errSecItemNotFound:
            cache = [:]
            exists = false
            failure = nil
            return [:]
        default:
            let message = Self.describe(status)
            failure = message
            throw KeyStoreError.Unavailable(message: message)
        }
    }

    public static let cancelled =
        "The question for your login password was cancelled, so this Mac can't reach your other devices."
    public static let refused =
        "macOS didn't let Aitvaras use its device key, so this Mac can't reach your other devices."

    static func describe(_ status: OSStatus) -> String {
        switch status {
        case errSecUserCanceled: return cancelled
        case errSecAuthFailed, errSecInteractionNotAllowed: return refused
        default:
            let text = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
            return "The Keychain refused the device key: \(text)"
        }
    }
}

/// The login Keychain.
public struct SystemKeychain: KeychainBackend {
    /// `SecKeychainSetUserInteractionAllowed` is process-wide: one caller
    /// at a time turns it off and back on.
    private static let quiet = NSLock()

    public init() {}

    private func query(_ service: String, _ account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    public func read(service: String, account: String, interactive: Bool) -> (OSStatus, Data?) {
        var request = query(service, account)
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        if interactive {
            let status = SecItemCopyMatching(request as CFDictionary, &result)
            return (status, result as? Data)
        }
        // The only switch that makes macOS refuse instead of asking for a
        // Keychain item's partition (kSecUseAuthenticationUIFail still asks).
        return Self.quiet.withLock {
            var before: DarwinBoolean = true
            SecKeychainGetUserInteractionAllowed(&before)
            SecKeychainSetUserInteractionAllowed(false)
            defer { SecKeychainSetUserInteractionAllowed(before.boolValue) }
            let status = SecItemCopyMatching(request as CFDictionary, &result)
            return (status, result as? Data)
        }
    }

    public func write(service: String, account: String, value: Data, exists: Bool) -> OSStatus {
        let item = query(service, account)
        if exists {
            return SecItemUpdate(item as CFDictionary, [kSecValueData as String: value] as CFDictionary)
        }
        var add = item
        add[kSecValueData as String] = value
        // Never leaves this Mac, readable once it was unlocked after boot.
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        add[kSecAttrLabel as String] = "Aitvaras keys"
        return SecItemAdd(add as CFDictionary, nil)
    }

    /// Removes a profile's item (tests and isolated profiles).
    public func remove(service: String, account: String) {
        SecItemDelete(query(service, account) as CFDictionary)
    }
}

/// A key store that keeps the key in memory only (package tests).
public final class MemoryKeyStore: DeviceKeyStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Data] = [:]
    /// When set, every call fails like a locked Keychain.
    public var refuses = false

    public init() {}

    public func load(name: String) throws -> Data? {
        try lock.withLock {
            if refuses { throw KeyStoreError.Unavailable(message: "The Keychain is locked.") }
            return values[name]
        }
    }

    public func store(name: String, value: Data) throws {
        try lock.withLock {
            if refuses { throw KeyStoreError.Unavailable(message: "The Keychain is locked.") }
            values[name] = value
        }
    }
}
