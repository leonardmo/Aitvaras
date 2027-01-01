import AitvarasCore
import AitvarasUpdates
import XCTest

@testable import AitvarasMacUI

/// The update's own rules (D32, #148). Sparkle's checks of the feed and
/// the archive run end to end in scripts/test-mac-update.sh.
@MainActor
final class UpdateTests: XCTestCase {
    func testOnlyTheApprovedVersionInstalls() {
        var gate = UpdateGate()
        XCTAssertFalse(gate.mayInstall("1.1.0"), "nothing without an approval")
        XCTAssertTrue(gate.approve("1.1.0"))
        XCTAssertTrue(gate.mayInstall("1.1.0"))
        // The feed changed after the card: a newer offer needs its own OK.
        XCTAssertFalse(gate.mayInstall("1.2.0"))
        XCTAssertFalse(gate.mayInstall(""))
        gate.finish()
        XCTAssertFalse(gate.mayInstall("1.1.0"), "an approval is used once")
    }

    func testAPinnedDeviceInstallsNothing() {
        var gate = UpdateGate(pinned: true)
        XCTAssertFalse(gate.approve("1.1.0"))
        XCTAssertFalse(gate.mayInstall("1.1.0"))
        gate.setPinned(false)
        XCTAssertTrue(gate.approve("1.1.0"))
        // Pinning after the OK withdraws it.
        gate.setPinned(true)
        XCTAssertFalse(gate.mayInstall("1.1.0"))
        gate.setPinned(false)
        XCTAssertFalse(gate.mayInstall("1.1.0"))
    }

    /// What Sparkle is told. A staged update that may no longer install is
    /// cancelled, not dismissed: Sparkle installs a dismissed one at quit.
    func testAStagedUpdateThatMayNotInstallIsCancelled() {
        XCTAssertEqual(AppUpdater.choice(allowed: true, staged: false), .install)
        XCTAssertEqual(AppUpdater.choice(allowed: true, staged: true), .install)
        XCTAssertEqual(AppUpdater.choice(allowed: false, staged: false), .dismiss)
        XCTAssertEqual(AppUpdater.choice(allowed: false, staged: true), .skip)
    }

    /// A cancelled staged update must not hide that version from later
    /// checks (Sparkle records `.skip` as "skipped").
    func testASkippedVersionIsForgottenBeforeTheNextCheck() throws {
        let suite = "app.aitvaras.update-tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set("1.1.0", forKey: "SUSkippedVersion")
        defaults.set("2.0.0", forKey: "SUSkippedMajorVersion")
        defaults.set("2.0.1", forKey: "SUSkippedMajorSubreleaseVersion")
        defaults.set("https://example.invalid/feed.xml", forKey: "SUFeedURL")
        AppUpdater.forgetSkipped(in: defaults)
        for key in ["SUSkippedVersion", "SUSkippedMajorVersion", "SUSkippedMajorSubreleaseVersion"] {
            XCTAssertNil(defaults.object(forKey: key), key)
        }
    }

    private var complete: [String: Any] {
        var info: [String: Any] = [
            "SUPublicEDKey": Data(repeating: 7, count: 32).base64EncodedString(),
            "SUFeedURL": "https://example.invalid/appcast.xml",
        ]
        for (key, value) in UpdateConfig.required { info[key] = value }
        info[UpdateConfig.feedAlwaysSigned] = 0
        return info
    }

    func testABuildUpdatesOnlyWithTheKeyAndEveryGuard() {
        XCTAssertNil(UpdateConfig.problem(in: complete))
        var noKey = complete
        noKey["SUPublicEDKey"] = ""
        XCTAssertNotNil(UpdateConfig.problem(in: noKey), "local and CI builds have no key")
        var shortKey = complete
        shortKey["SUPublicEDKey"] = Data(repeating: 7, count: 16).base64EncodedString()
        XCTAssertNotNil(UpdateConfig.problem(in: shortKey))
        var garbageKey = complete
        garbageKey["SUPublicEDKey"] = "not base64!"
        XCTAssertNotNil(UpdateConfig.problem(in: garbageKey))
        var http = complete
        http["SUFeedURL"] = "http://example.invalid/appcast.xml"
        XCTAssertNotNil(UpdateConfig.problem(in: http))
        for (key, value) in UpdateConfig.required {
            var missing = complete
            missing[key] = nil
            XCTAssertNotNil(UpdateConfig.problem(in: missing), "\(key) missing")
            var flipped = complete
            flipped[key] = !value
            XCTAssertNotNil(UpdateConfig.problem(in: flipped), "\(key) flipped")
        }
        for value in [nil, 1, 0.5, -1, "0"] as [Any?] {
            var changed = complete
            changed[UpdateConfig.feedAlwaysSigned] = value
            XCTAssertNotNil(UpdateConfig.problem(in: changed), "\(String(describing: value))")
        }
    }

    /// The app's own Info.plist has every guard; only the key comes from
    /// the release workflow.
    func testTheAppsInfoPlistHasEveryGuard() throws {
        let plist = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../App/Info.plist")
        var info = try XCTUnwrap(
            PropertyListSerialization.propertyList(from: Data(contentsOf: plist), format: nil) as? [String: Any])
        XCTAssertNotNil(UpdateConfig.problem(in: info), "no key yet")
        info["SUPublicEDKey"] = complete["SUPublicEDKey"]
        XCTAssertNil(UpdateConfig.problem(in: info))
    }

    /// The release workflow and `make install-mac` check a build for the
    /// same settings the app asks for.
    func testTheReleaseCheckHasEveryGuard() throws {
        let script = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../../../scripts/mac-update-settings-check.sh")
        let lines = try String(contentsOf: script, encoding: .utf8).split(separator: "\n").map(String.init)
        let wanted = UpdateConfig.required.map { "\($0) bool \($1)" } + ["\(UpdateConfig.feedAlwaysSigned) integer 0"]
        let checked = lines.filter { $0.hasPrefix("SU") }
        XCTAssertEqual(Set(checked), Set(wanted))
    }

    /// The test bundle has no update key: the section says so, and no
    /// button can start anything.
    func testNoKeyNoUpdateAndTheCoreAsksBeforeInstalling() async throws {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-updates-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        let updates = UpdatesModel(core: session.core, bundle: Bundle(for: Self.self), enabled: true)
        guard case .unsupported = updates.state else {
            await session.close()
            return XCTFail("\(updates.state)")
        }
        updates.check()
        updates.requestUpdate()
        XCTAssertNil(updates.card)
        XCTAssertFalse(updates.asking)
        let off = UpdatesModel(core: session.core, enabled: false)
        XCTAssertEqual(off.state, .unsupported("Updates are off in this test profile."))

        // The core's card comes first; the installer runs only after the
        // OK, with exactly the offered version, and never for a downgrade.
        let installer = RecordingInstaller()
        let cards = CardCatcher()
        let core = session.core
        let denied = Task { try await core.updateApp(
            app: "Test", running: "1.0.0", offered: "1.1.0", keychainAsks: false, installer: installer, listener: cards) }
        let first = try await cards.next()
        try await core.deny(cardId: first.0, reason: nil)
        let deniedResult = try await denied.value
        XCTAssertFalse(deniedResult)
        XCTAssertEqual(installer.versions, [])
        let approved = Task { try await core.updateApp(
            app: "Test", running: "1.0.0", offered: "1.1.0", keychainAsks: false, installer: installer, listener: cards) }
        let second = try await cards.next()
        XCTAssertTrue(second.1.contains("1.0.0") && second.1.contains("1.1.0"), second.1)
        try await core.approve(cardId: second.0, forProject: false)
        let approvedResult = try await approved.value
        XCTAssertTrue(approvedResult)
        XCTAssertEqual(installer.versions, ["1.1.0"])
        do {
            _ = try await core.updateApp(
                app: "Test", running: "1.1.0", offered: "1.0.0", keychainAsks: false, installer: installer, listener: cards)
            XCTFail("a downgrade got a card")
        } catch {}
        XCTAssertEqual(installer.versions, ["1.1.0"])
        await session.close()
    }

    /// Only a build signed by an Apple team keeps its Keychain item across
    /// updates; anything else gets the card's Keychain sentence.
    func testOnlyABuildWithAnAppleTeamSkipsTheKeychainSentence() async throws {
        let unsigned = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-unsigned-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: unsigned, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: unsigned) }
        XCTAssertFalse(UpdatesModel.hasAppleTeam(unsigned), "unsigned")
        XCTAssertFalse(UpdatesModel.hasAppleTeam(unsigned.appendingPathComponent("missing")), "missing")
        // Apple's own apps are platform code, without a team.
        XCTAssertFalse(UpdatesModel.hasAppleTeam(URL(fileURLWithPath: "/System/Applications/Calculator.app")))
        // What the Update button passes to the core.
        let asksUnsigned = await UpdatesModel.keychainAsks(at: unsigned)
        XCTAssertTrue(asksUnsigned)
        let asksMissing = await UpdatesModel.keychainAsks(at: unsigned.appendingPathComponent("missing"))
        XCTAssertTrue(asksMissing)
    }
}

private final class RecordingInstaller: AppInstaller, @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [String] = []
    var versions: [String] { lock.withLock { seen } }

    func install(version: String) -> String? {
        lock.withLock { seen.append(version) }
        return nil
    }
}

final class CardCatcher: AppUpdateListener, @unchecked Sendable {
    private let lock = NSLock()
    private var cards: [(String, String)] = []

    func confirm(cardId: String, summary: String) {
        lock.withLock { cards.append((cardId, summary)) }
    }

    /// The next card, waiting up to 20 s.
    func next() async throws -> (String, String) {
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            if let card = lock.withLock({ cards.isEmpty ? nil : cards.removeFirst() }) { return card }
            try await Task.sleep(for: .milliseconds(5))
        }
        throw CancellationError()
    }
}

/// What a notification needs from the window (DS29).
final class NotificationRuleTests: XCTestCase {
    func testTheChatOnScreenPostsNothing() {
        let notifier = MacNotifier(enabled: false)
        func about(_ chat: String?) -> NotificationRequest {
            NotificationRequest(id: "1", title: "", body: "", needsYou: true, chat: chat, silent: false)
        }
        XCTAssertTrue(notifier.isNews(about("a")))
        notifier.looking(at: "a")
        XCTAssertFalse(notifier.isNews(about("a")))
        XCTAssertTrue(notifier.isNews(about("b")), "another chat's card")
        XCTAssertTrue(notifier.isNews(about(nil)), "a device's news")
        notifier.looking(at: nil)
        XCTAssertTrue(notifier.isNews(about("a")), "the app isn't in front")
    }
}
