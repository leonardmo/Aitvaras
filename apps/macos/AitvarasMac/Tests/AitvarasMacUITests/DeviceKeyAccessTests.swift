import AitvarasCore
import AppKit
import Security
import XCTest
@testable import AitvarasMacUI

/// A Keychain that answers like macOS does for a self-signed build after an
/// update (D32): readable, refused, or the question cancelled.
final class FakeKeychain: KeychainBackend, @unchecked Sendable {
    enum Answer { case allow, refuse, cancel }

    private let lock = NSLock()
    private var _answer: Answer = .allow
    private var _item: Data?
    private(set) var writes = 0
    /// Overrides the status of a read with questions off.
    var quietStatus: OSStatus?
    /// Every write fails with this.
    var writeFailure: OSStatus?
    private(set) var interactiveReads = 0
    private(set) var accounts: Set<String> = []

    var answer: Answer {
        get { lock.withLock { _answer } }
        set { lock.withLock { _answer = newValue } }
    }

    var item: Data? {
        get { lock.withLock { _item } }
        set { lock.withLock { _item = newValue } }
    }

    func read(service: String, account: String, interactive: Bool) -> (OSStatus, Data?) {
        lock.withLock {
            if interactive { interactiveReads += 1 }
            if !interactive, let quietStatus { return (quietStatus, nil) }
            guard let item = _item else { return (errSecItemNotFound, nil) }
            switch _answer {
            case .allow: return (errSecSuccess, item)
            // Without interaction macOS refuses instead of asking.
            case .refuse: return (interactive ? errSecAuthFailed : errSecInteractionNotAllowed, nil)
            case .cancel: return (interactive ? errSecUserCanceled : errSecInteractionNotAllowed, nil)
            }
        }
    }

    func write(service: String, account: String, value: Data, exists: Bool) -> OSStatus {
        lock.withLock {
            if let writeFailure { return writeFailure }
            guard _answer == .allow || _item == nil else { return errSecAuthFailed }
            if !exists, _item != nil { return errSecDuplicateItem }
            writes += 1
            accounts.insert("\(service)/\(account)")
            _item = value
            return errSecSuccess
        }
    }
}

/// The Keychain store keeps everything in one item and never takes a failed
/// read for an empty Keychain.
final class KeychainKeyStoreTests: XCTestCase {
    func testEverythingGoesIntoOneItemReadOnce() throws {
        let keychain = FakeKeychain()
        let store = KeychainKeyStore(account: "/profile", backend: keychain)
        XCTAssertEqual(store.access(), .ready, "nothing stored yet asks nothing")
        XCTAssertNil(try store.load(name: "device-identity"))
        try store.store(name: "device-identity", value: Data([1, 2]))
        try store.store(name: "other", value: Data([3]))
        XCTAssertEqual(keychain.accounts.count, 1, "one Keychain item")

        // A new launch reads the item once and has both values.
        let next = KeychainKeyStore(account: "/profile", backend: keychain)
        XCTAssertEqual(next.access(), .ready)
        XCTAssertEqual(try next.load(name: "device-identity"), Data([1, 2]))
        XCTAssertEqual(try next.load(name: "other"), Data([3]))
        XCTAssertEqual(keychain.interactiveReads, 2, "one read per launch")
    }

    func testARefusedReadThrowsAndWritesNothing() throws {
        let keychain = FakeKeychain()
        try KeychainKeyStore(account: "/p", backend: keychain).store(name: "device-identity", value: Data([7]))
        keychain.answer = .refuse
        let store = KeychainKeyStore(account: "/p", backend: keychain)
        XCTAssertEqual(store.access(), .macOSWillAsk)
        XCTAssertThrowsError(try store.load(name: "device-identity")) { error in
            XCTAssertTrue("\(error)".contains("let Aitvaras use its device key"), "\(error)")
        }
        XCTAssertThrowsError(try store.store(name: "device-identity", value: Data([9])))
        XCTAssertEqual(keychain.writes, 1, "the key was never replaced")
        XCTAssertEqual(keychain.item, try PropertyListEncoder().encode(["device-identity": Data([7])]))
    }

    func testACancelledQuestionThrowsAndWritesNothing() throws {
        let keychain = FakeKeychain()
        try KeychainKeyStore(account: "/p", backend: keychain).store(name: "device-identity", value: Data([7]))
        keychain.answer = .cancel
        let store = KeychainKeyStore(account: "/p", backend: keychain)
        XCTAssertThrowsError(try store.load(name: "device-identity")) { error in
            XCTAssertTrue("\(error)".contains("was cancelled"), "\(error)")
        }
        XCTAssertEqual(keychain.writes, 1)

        XCTAssertNotNil(store.readFailure)

        // Allowed on the next try: the same key, and no failure left over.
        keychain.answer = .allow
        XCTAssertEqual(try store.load(name: "device-identity"), Data([7]))
        XCTAssertNil(store.readFailure)
    }

    func testAFailureIsForgottenWhenTheItemIsGoneOrANewAttemptStarts() throws {
        let keychain = FakeKeychain()
        try KeychainKeyStore(account: "/p", backend: keychain).store(name: "device-identity", value: Data([1]))
        keychain.answer = .refuse
        let store = KeychainKeyStore(account: "/p", backend: keychain)
        XCTAssertThrowsError(try store.load(name: "device-identity"))
        XCTAssertNotNil(store.readFailure)
        store.clearReadFailure()
        XCTAssertNil(store.readFailure, "a new attempt starts clean")

        XCTAssertThrowsError(try store.load(name: "device-identity"))
        keychain.item = nil  // the item was removed meanwhile
        XCTAssertNil(try store.load(name: "device-identity"))
        XCTAssertNil(store.readFailure, "nothing stored is no read failure")
    }

    func testAFailedWriteThrowsAndIsNotKept() throws {
        let keychain = FakeKeychain()
        keychain.writeFailure = errSecWrPerm
        let store = KeychainKeyStore(account: "/p", backend: keychain)
        XCTAssertThrowsError(try store.store(name: "device-identity", value: Data([1])))
        XCTAssertNil(try store.load(name: "device-identity"), "an unsaved key isn't handed out")
    }

    func testBothQuietRefusalsMeanMacOSWillAsk() throws {
        let keychain = FakeKeychain()
        try KeychainKeyStore(account: "/p", backend: keychain).store(name: "device-identity", value: Data([1]))
        for status in [errSecInteractionNotAllowed, errSecAuthFailed] {
            keychain.quietStatus = status
            XCTAssertEqual(KeychainKeyStore(account: "/p", backend: keychain).access(), .macOSWillAsk, "\(status)")
        }
        keychain.quietStatus = errSecItemNotFound
        XCTAssertEqual(KeychainKeyStore(account: "/p", backend: keychain).access(), .ready)
    }

    func testAnUnreadableItemIsNeverTakenForEmpty() {
        let keychain = FakeKeychain()
        keychain.item = Data("garbage".utf8)
        let store = KeychainKeyStore(account: "/p", backend: keychain)
        XCTAssertThrowsError(try store.load(name: "device-identity"))
        XCTAssertThrowsError(try store.store(name: "device-identity", value: Data([1])))
        XCTAssertEqual(keychain.writes, 0)
    }
}

/// The app explains macOS's question before the read, and a refused or
/// cancelled read leaves a state with Try Again, never a new key.
@MainActor
final class DeviceKeyAccessTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-keyaccess-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        session = try await open()
    }

    override func tearDown() async throws {
        await session?.close()
        session = nil
        try? FileManager.default.removeItem(at: directory)
    }

    private func open() async throws -> AppSession {
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false, userCheck: TestUserCheck())
        await session.firstContent(within: .seconds(10))
        return session
    }

    private func connect(_ session: AppSession, _ keychain: FakeKeychain) async {
        let keys = KeychainKeyStore(account: directory.path, backend: keychain)
        await session.connectDevices(
            keys: keys, peersFile: directory.appendingPathComponent("peers.json"),
            name: "Test Mac", version: "0.0.0")
    }

    /// The first key, made by the version before the update.
    private func firstKey(_ keychain: FakeKeychain) async throws -> String {
        await connect(session, keychain)
        let id = try XCTUnwrap(session.deviceId, session.devicesProblem ?? "")
        await session.close()
        session = try await open()
        return id
    }

    func testAllowedAfterTheExplanationKeepsTheKey() async throws {
        let keychain = FakeKeychain()
        let id = try await firstKey(keychain)
        keychain.answer = .refuse  // macOS would ask
        let reads = keychain.interactiveReads
        await connect(session, keychain)
        XCTAssertEqual(session.deviceKeyNotice, .macOSWillAsk)
        XCTAssertNil(session.deviceId)
        XCTAssertEqual(keychain.interactiveReads, reads, "nothing read before the explanation")

        keychain.answer = .allow  // the user chose Always Allow
        await session.continueWithDeviceKey()
        XCTAssertEqual(session.deviceId, id, "the same device key")
        XCTAssertNil(session.deviceKeyNotice)
        XCTAssertNil(session.devicesProblem)
    }

    func testARefusedReadShowsTryAgainAndNeverMakesANewKey() async throws {
        let keychain = FakeKeychain()
        let id = try await firstKey(keychain)
        let writes = keychain.writes
        keychain.answer = .refuse
        await connect(session, keychain)
        await session.continueWithDeviceKey()
        XCTAssertNil(session.deviceId)
        guard case .failed(let message) = session.deviceKeyNotice else {
            return XCTFail("no failure shown: \(String(describing: session.deviceKeyNotice))")
        }
        XCTAssertTrue(message.contains("didn't let Aitvaras"), message)
        XCTAssertTrue(session.canRetryDeviceKey)
        XCTAssertEqual(keychain.writes, writes, "no new key")

        session.postponeDeviceKey()
        XCTAssertNil(session.deviceKeyNotice)
        XCTAssertNotNil(session.devicesProblem, "Add device still says why")

        keychain.answer = .allow
        await session.continueWithDeviceKey()
        XCTAssertEqual(session.deviceId, id)
        XCTAssertEqual(keychain.writes, writes)
    }

    func testACancelledQuestionShowsTryAgain() async throws {
        let keychain = FakeKeychain()
        let id = try await firstKey(keychain)
        keychain.answer = .cancel
        await connect(session, keychain)
        XCTAssertEqual(session.deviceKeyNotice, .macOSWillAsk)
        await session.continueWithDeviceKey()
        guard case .failed(let message) = session.deviceKeyNotice else {
            return XCTFail("no failure shown")
        }
        XCTAssertTrue(message.contains("was cancelled"), message)
        XCTAssertNil(session.deviceId)

        keychain.answer = .allow
        await session.continueWithDeviceKey()
        XCTAssertEqual(session.deviceId, id)
    }

    /// A failure that isn't about reading the stored key (here a first
    /// key that can't be saved) stays on Add device, without the dialog
    /// that says the key is still there.
    func testOtherFailuresShowNoKeyDialog() async throws {
        let keychain = FakeKeychain()
        keychain.writeFailure = errSecWrPerm
        await connect(session, keychain)
        XCTAssertNil(session.deviceId)
        XCTAssertNotNil(session.devicesProblem)
        XCTAssertNil(session.deviceKeyNotice)
    }

    /// An item that can't be decoded opens the dialog and is never
    /// replaced by a new key.
    func testAnUnreadableItemShowsTheDialog() async throws {
        let keychain = FakeKeychain()
        keychain.item = Data("garbage".utf8)
        await connect(session, keychain)
        XCTAssertNil(session.deviceId)
        guard case .failed(let message) = session.deviceKeyNotice else {
            return XCTFail("no dialog for an unreadable item")
        }
        XCTAssertTrue(message.contains("can't be read"), message)
        XCTAssertEqual(keychain.writes, 0)
    }

    func testAReadableKeyAsksNothing() async throws {
        let keychain = FakeKeychain()
        let id = try await firstKey(keychain)
        await connect(session, keychain)
        XCTAssertEqual(session.deviceId, id)
        XCTAssertNil(session.deviceKeyNotice)
    }
}
