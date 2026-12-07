import Foundation
import Security

/// The device key in the Mac's Keychain (D9, secrets only in the OS secret
/// store). The core asks for it once when it connects to other devices and
/// never logs it.
///
/// One Keychain item per state directory (`account`), so an isolated profile
/// gets its own device identity and never touches the real one.
public final class KeychainKeyStore: DeviceKeyStore, @unchecked Sendable {
    private let service: String
    private let account: String

    public init(service: String = "app.aitvaras.next.device", account: String) {
        self.service = service
        self.account = account
    }

    private func query(_ name: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: "\(account)#\(name)",
        ]
    }

    public func load(name: String) throws -> Data? {
        var request = query(name)
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &result)
        switch status {
        case errSecSuccess:
            return result as? Data
        case errSecItemNotFound:
            return nil
        default:
            throw KeyStoreError.Unavailable(message: Self.describe(status))
        }
    }

    public func store(name: String, value: Data) throws {
        let item = query(name)
        let update: [String: Any] = [kSecValueData as String: value]
        var status = SecItemUpdate(item as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var add = item
            add[kSecValueData as String] = value
            // Never leaves this Mac, readable once it was unlocked after boot.
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            add[kSecAttrLabel as String] = "Aitvaras device key"
            status = SecItemAdd(add as CFDictionary, nil)
        }
        guard status == errSecSuccess else {
            throw KeyStoreError.Unavailable(message: Self.describe(status))
        }
    }

    /// Removes this profile's key (tests and isolated profiles).
    public func remove(name: String) {
        SecItemDelete(query(name) as CFDictionary)
    }

    private static func describe(_ status: OSStatus) -> String {
        let text = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
        return "The Keychain refused the device key: \(text)"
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
