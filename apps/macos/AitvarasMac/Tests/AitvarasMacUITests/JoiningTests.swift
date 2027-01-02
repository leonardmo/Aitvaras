import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Answers the system's user check for a test, and keeps what was asked.
final class TestUserCheck: UserCheck, @unchecked Sendable {
    private let lock = NSLock()
    private var questions: [String] = []
    private var next: UserCheckResult = .confirmed

    var answer: UserCheckResult {
        get { lock.withLock { next } }
        set { lock.withLock { next = newValue } }
    }
    var asked: [String] { lock.withLock { questions } }

    func confirm(_ reason: String) async -> UserCheckResult {
        lock.withLock {
            questions.append(reason)
            return next
        }
    }
}

/// Adding a device on the Mac (devices-and-sync.md, "Adding a device")
/// against the real core over loopback: three Macs, no server.
@MainActor
final class JoiningTests: XCTestCase {
    private struct Mac {
        let session: AppSession
        let check: TestUserCheck
    }

    private var directory: URL!
    private var macs: [Mac] = []

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-joining-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDown() async throws {
        for mac in macs { await mac.session.close() }
        macs = []
        try? FileManager.default.removeItem(at: directory)
    }

    private func mac(_ name: String) async throws -> Mac {
        let folder = directory.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let check = TestUserCheck()
        let session = try await AppSession.open(
            database: folder.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false, userCheck: check)
        macs.append(Mac(session: session, check: check))
        await session.connectDevices(
            keys: MemoryKeyStore(), peersFile: folder.appendingPathComponent("peers.json"),
            name: name, version: "0.0.0")
        XCTAssertNil(session.devicesProblem)
        return Mac(session: session, check: check)
    }

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(30)
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    private func link(from mac: Mac) async throws -> String {
        await mac.session.showPairingLink()
        return try XCTUnwrap(mac.session.pairingOffer, mac.session.lastError ?? "no link").link
    }

    /// First and Second belong together; Third was paired on First and waits.
    private func waiting() async throws -> (Mac, Mac, Mac) {
        let first = try await mac("First")
        let second = try await mac("Second")
        let paired = await second.session.pair(link: try await link(from: first))
        XCTAssertEqual(paired, .paired, second.session.lastError ?? "")
        try await until("both online") {
            first.session.devices.first?.isOnline == true && second.session.devices.first?.isOnline == true
        }
        let third = try await mac("Third")
        let joined = await third.session.pair(link: try await link(from: first))
        XCTAssertEqual(joined, .paired, third.session.lastError ?? "")
        try await until("the question on the second Mac") { second.session.devicesToLetIn.count == 1 }
        return (first, second, third)
    }

    /// A new chat on another Mac starts with its files and in its own
    /// worktree; refused, the message and its files stay (#467).
    func testANewChatElsewhereTakesItsFilesAlong() async throws {
        let first = try await mac("First")
        let second = try await mac("Second")
        let paired = await second.session.pair(link: try await link(from: first))
        XCTAssertEqual(paired, .paired, second.session.lastError ?? "")
        let me = try XCTUnwrap(second.session.deviceId)
        try await until("that it can ask") {
            second.session.devices.first?.details?.access.first { $0.device == me }?.ask == .canAsk
        }
        let used = try XCTUnwrap(second.session.devices.first)
        let place = Place.device(used.id)
        await second.session.askAccess(to: place)
        try await until("the card") { first.session.accessAsks.count == 1 }
        await first.session.answer(try XCTUnwrap(first.session.accessAsks.first), allowed: true)
        try await until("the yes") { used.takesChats }

        let file = directory.appendingPathComponent("notes.txt")
        try Data("remember the milk".utf8).write(to: file)
        let draft = second.session.drafts[.newChat(project: nil)]
        draft.text = "Read it"
        second.session.attach(files: [file], to: draft)
        try await until("the file") { draft.ready.count == 1 }
        func start(worktree: Bool) async -> Bool {
            await second.session.startChat(
                from: draft, in: nil, on: place, agent: .claudeCode, text: draft.text, mode: nil, worktree: worktree,
                attachments: draft.ready, model: nil, effort: nil, account: nil)
        }
        // General has no repository there, so no worktree either.
        let refused = await start(worktree: true)
        XCTAssertFalse(refused)
        XCTAssertNotNil(second.session.lastError)
        XCTAssertEqual(draft.text, "Read it")
        XCTAssertEqual(draft.ready.count, 1)
        XCTAssertTrue(first.session.chats.rows.isEmpty)

        second.session.lastError = nil
        let started = await start(worktree: false)
        XCTAssertTrue(started, second.session.lastError ?? "")
        XCTAssertTrue(draft.staged.isEmpty)
        try await until("the chat on the first Mac") { first.session.chats.rows.count == 1 }
        let id = try XCTUnwrap(first.session.chats.rows.first).id
        first.session.select(.chat(id, on: .mac))
        try await until("its file there") {
            first.session.openChat?.transcript.window.rows.contains { "\($0)".contains("notes.txt") } == true
        }
    }

    /// One press on the new Mac and one confirmation on a Mac that may
    /// (#624): the request, its card, a cancelled check, and the yes.
    func testAMacAsksToUseAnotherAndIsLetInThere() async throws {
        let first = try await mac("First")
        let second = try await mac("Second")
        let paired = await second.session.pair(link: try await link(from: first))
        XCTAssertEqual(paired, .paired, second.session.lastError ?? "")
        try await until("both online") {
            first.session.devices.first?.isOnline == true && second.session.devices.first?.isOnline == true
        }
        let me = try XCTUnwrap(second.session.deviceId)
        let used = try XCTUnwrap(second.session.devices.first)
        let place = Place.device(used.id)
        func own() -> AccessRow? { used.details?.access.first { $0.device == me } }
        try await until("that it can ask") { own()?.ask == .canAsk }

        await second.session.askAccess(to: place)
        XCTAssertNil(second.session.lastError)
        try await until("the card on the first Mac") { first.session.accessAsks.count == 1 }
        let request = try XCTUnwrap(first.session.accessAsks.first)
        XCTAssertEqual(request.place, .mac)
        XCTAssertEqual(request.row.device, me)
        XCTAssertEqual(request.notification(me: first.session.deviceId), "device-asks-\(used.id)-\(me)")
        // The Mac that asks sees that it waits, and gets no card itself.
        try await until("that it waits") { if case .waits = own()?.ask { true } else { false } }
        XCTAssertTrue(second.session.accessAsks.isEmpty)

        first.check.answer = .cancelled
        await first.session.answer(request, allowed: true)
        XCTAssertEqual(first.session.accessAsks, [request])
        XCTAssertEqual(own()?.allowed, false)

        first.check.answer = .confirmed
        await first.session.answer(request, allowed: true)
        XCTAssertNil(first.session.lastError)
        XCTAssertEqual(first.check.asked.last, "let “Second” use this Mac")
        try await until("the yes") { own()?.allowed == true && first.session.accessAsks.isEmpty }
        // The same answer again counts for nothing.
        await first.session.answer(request, allowed: false)
        XCTAssertNotNil(first.session.lastError)
        XCTAssertEqual(own()?.allowed, true)
    }

    /// Without the user's check nothing reaches the core: no link, no
    /// pairing, no new key.
    func testNothingIsPairedWithoutTheUserCheck() async throws {
        let first = try await mac("First")
        let second = try await mac("Second")
        let good = try await link(from: first)
        for answer in [UserCheckResult.cancelled, .failed("Not you.")] {
            second.session.lastError = nil
            second.check.answer = answer
            let paired = await second.session.pair(link: good)
            XCTAssertEqual(paired, .cancelled)
            await second.session.showPairingLink()
            XCTAssertNil(second.session.pairingOffer)
            XCTAssertFalse(second.session.group.pairingOpen)
            XCTAssertEqual(second.session.lastError, answer == .cancelled ? nil : "Not you.")
        }
        XCTAssertTrue(second.session.devices.isEmpty)
        // The link wasn't used up.
        second.check.answer = .confirmed
        let paired = await second.session.pair(link: good)
        XCTAssertEqual(paired, .paired, second.session.lastError ?? "")
        // A used link goes away on the Mac that showed it.
        try await until("the link gone") { first.session.pairingOffer == nil }
    }

    /// What a device said last still counts for its project while it is
    /// online, and for nothing once it can't be reached.
    func testAProjectCountsADevicesChatsOnlyWhileItIsOnline() async throws {
        let first = try await mac("First")
        let second = try await mac("Second")
        let paired = await second.session.pair(link: try await link(from: first))
        XCTAssertEqual(paired, .paired, second.session.lastError ?? "")
        try await until("both online") {
            first.session.devices.first?.isOnline == true && second.session.devices.first?.isOnline == true
        }
        let device = try XCTUnwrap(first.session.devices.first)
        try await second.session.core.setDeviceAccess(
            device: try XCTUnwrap(second.session.devices.first).id, allowed: true)
        try await until("its chats and a project") {
            device.isCurrent && device.chats.hasLoaded && !first.session.projects.rows.isEmpty
        }
        let project = try XCTUnwrap(first.session.projects.rows.first)
        var chat = GallerySample.sidebar.projects[0].chats[0].chat
        chat.projectId = project.id
        chat.state = .running
        device.chats.apply([.reset(chats: [chat])])
        func shown() -> SidebarModel.Project? {
            SidebarView(session: first.session, appearance: .shared).model.projects.first { $0.id == project.id }
        }
        XCTAssertEqual(shown()?.status?.kind, .running)
        XCTAssertEqual(shown()?.running, 1)

        await second.session.close()
        try await until("the device offline") { !device.isOnline }
        XCTAssertEqual(shown()?.chats.map(\.chat.id), [chat.id], "still listed")
        XCTAssertNil(shown()?.status)
        XCTAssertEqual(shown()?.running, 0)
    }

    func testAThirdMacWaitsUntilTheUserLetsItInOnTheSecond() async throws {
        let (first, second, third) = try await waiting()
        let asked = try XCTUnwrap(second.session.devicesToLetIn.first)
        XCTAssertEqual(asked.name, "Third")
        XCTAssertEqual(asked.introducedBy, "First")

        // The waiting Mac says where, with the same code.
        try await until("the third Mac waiting") {
            if case .waiting(let on, _) = third.session.group.state { return !on.isEmpty }
            return false
        }
        guard case .waiting(let on, let code) = third.session.group.state else { return XCTFail() }
        XCTAssertEqual(on, ["Second"])
        XCTAssertEqual(code, asked.code)
        XCTAssertFalse(code.isEmpty)
        // The Mac that paired it can't say yes itself.
        XCTAssertTrue(first.session.devicesToLetIn.isEmpty)
        await first.session.letIn(asked)
        XCTAssertNotNil(first.session.lastError)

        // Closing Touch ID, or not passing it, lets nothing in.
        for answer in [UserCheckResult.cancelled, .failed("Not you.")] {
            second.check.answer = answer
            await second.session.letIn(asked)
            XCTAssertEqual(second.session.devicesToLetIn.map(\.id), [asked.id])
        }
        second.session.lastError = nil
        XCTAssertFalse(second.session.devices.contains { $0.id == asked.id })

        second.check.answer = .confirmed
        await second.session.letIn(asked)
        XCTAssertNil(second.session.lastError)
        XCTAssertEqual(second.check.asked.last, "let “Third” join your devices")
        try await until("the third Mac in") {
            third.session.group.state == .member && third.session.devices.count == 2
                && first.session.group.waiting.isEmpty && second.session.group.waiting.isEmpty
        }
        XCTAssertEqual(Set(third.session.devices.map(\.name)), ["First", "Second"])
    }

    func testATurnedDownMacIsToldAndStaysOut() async throws {
        let (first, second, third) = try await waiting()
        let asked = try XCTUnwrap(second.session.devicesToLetIn.first)
        let questions = second.check.asked.count
        await second.session.turnDown(asked)
        XCTAssertNil(second.session.lastError)
        XCTAssertEqual(second.check.asked.count, questions, "saying no needs no check")
        try await until("nothing waiting") {
            first.session.group.waiting.isEmpty && second.session.group.waiting.isEmpty
        }
        try await until("the third Mac told") {
            if case .removed = third.session.group.state { return true }
            return false
        }
        XCTAssertFalse(second.session.devices.contains { $0.id == asked.id })
    }

    /// Stop Waiting forgets the Mac it paired with, on this Mac only: the
    /// others still show it waiting. Refused on a Mac that doesn't wait.
    func testAWaitingMacStopsWaitingOnItselfOnly() async throws {
        let (first, second, third) = try await waiting()
        try await until("the third Mac waiting") {
            if case .waiting = third.session.group.state { return true }
            return false
        }
        await third.session.stopWaiting()
        XCTAssertNil(third.session.lastError)
        try await until("the third Mac alone") { third.session.group.state == .alone }
        XCTAssertTrue(third.session.devices.isEmpty)
        // The others were never told: it still waits there.
        XCTAssertEqual(second.session.devicesToLetIn.count, 1)
        XCTAssertEqual(first.session.group.waiting.count, 1)

        // Refused, and nothing changes, where nothing waits.
        for mac in [first, third] {
            let before = mac.session.group.state
            mac.session.lastError = nil
            await mac.session.stopWaiting()
            XCTAssertNotNil(mac.session.lastError)
            XCTAssertEqual(mac.session.group.state, before)
        }
        XCTAssertEqual(first.session.devices.count, 1)
    }

    // MARK: What the cards say

    private func device(
        _ name: String, screen: Bool = true, can: Bool = true, on: [String] = []
    ) -> WaitingDevice {
        WaitingDevice(
            id: "id", name: name, hasScreen: screen, code: "ABCD-EFGH", introducedBy: "Home server",
            canApprove: can, approveOn: on)
    }

    func testTheCardSaysWhatTheUserDecides() {
        let phone = JoinCardContent(device("Phone"))
        XCTAssertEqual(phone.title, "Let “Phone” join your devices?")
        XCTAssertEqual(phone.subtitle, "A device with a screen, paired on Home server")
        XCTAssertEqual(phone.code, "ABCD-EFGH")
        XCTAssertTrue(phone.asks)
        XCTAssertTrue(JoinCardContent(device("Box", screen: false)).subtitle.hasPrefix("A server"))
        XCTAssertEqual(JoinCardContent(device("")).title, "Let a device without a name join your devices?")
        let elsewhere = JoinCardContent(device("Phone", can: false, on: ["Tablet", "Laptop"]))
        XCTAssertFalse(elsewhere.asks)
        XCTAssertTrue(elsewhere.note.contains("Tablet or Laptop"), elsewhere.note)
    }

    func testTheWaitingMacSaysWhereToSayYes() {
        XCTAssertEqual(
            OwnStateContent(.waiting(on: ["Mac", "Phone"], code: "ABCD-EFGH"))?.title,
            "Waiting for your OK on Mac or Phone")
        XCTAssertEqual(OwnStateContent(.removed(by: "Phone"))?.title, "This Mac was removed on Phone")
        XCTAssertEqual(OwnStateContent(.removed(by: nil))?.title, "This Mac was removed")
        XCTAssertTrue(OwnStateContent(.waiting(on: [], code: "ABCD-EFGH"))?.stops == true)
        XCTAssertTrue(OwnStateContent(.removed(by: nil))?.stops == false)
        XCTAssertNil(OwnStateContent(.member))
        XCTAssertNil(OwnStateContent(.alone))
    }

    func testADeviceOutOfReachNamesItsServer() {
        func row(_ link: DeviceLink, through: String?) -> DeviceRow {
            DeviceRow(
                id: "id", name: "Phone", hasScreen: true, link: link, appVersion: nil, newer: false,
                syncsThrough: through)
        }
        XCTAssertEqual(row(.offline, through: "Home server").status, "Syncs through Home server")
        XCTAssertEqual(row(.offline, through: nil).status, "Offline")
        XCTAssertEqual(row(.online, through: nil).status, "Online")
    }

    func testAnOutdatedPairNamesTheSideThatHasToUpdate() {
        XCTAssertEqual(row(.updateNeeded).updateNotice, "Server needs an update")
        XCTAssertEqual(row(.updateNeeded, newer: true).updateNotice, "This Mac needs an update to sync with Server")
    }

    func testAChatThatLoadsSaysWhatItWaitsFor() {
        func text(_ link: DeviceLink, mayUse: Bool? = true, newer: Bool = false) -> String {
            row(link, newer: newer).loading(DeviceReach(link: link, mayUse: mayUse))
        }
        XCTAssertEqual(text(.online), "Getting the chat from Server…")
        XCTAssertEqual(text(.connecting), "Connecting to Server…")
        XCTAssertEqual(text(.offline), "Server can't be reached now. The chat comes when it's back.")
        XCTAssertEqual(text(.online, mayUse: false), "Server doesn't allow this Mac.")
        XCTAssertEqual(text(.updateNeeded), "Server needs an update.")
        XCTAssertEqual(text(.updateNeeded, newer: true), "This Mac needs an update to sync with Server.")
    }

    /// #744: what a newer version sends and this one can't read.
    func testAnUnreadableChatSaysToUpdateThisMac() {
        var server = row(.online)
        server.unread = true
        server.unreadChats = ["a"]
        XCTAssertEqual(server.unreadNotice, "Update this Mac to see everything from Server")
        XCTAssertEqual(server.loading(.current, chat: "a"), "Update this Mac to see this chat.")
        XCTAssertEqual(server.loading(.current, chat: "b"), "Getting the chat from Server…")
        XCTAssertEqual(server.unreadNote("a"), "Update this Mac to see all of this chat.")
        XCTAssertNil(server.unreadNote("b"))
        // Out of reach says more.
        server.link = .offline
        XCTAssertEqual(server.loading(.offline, chat: "a"), "Server can't be reached now. The chat comes when it's back.")
    }

    /// #565: a report names the program, not the agent's title.
    func testAMissingAgentShowsItsInstallCommand() {
        let tools = [
            ToolRow(name: "claude", found: false, install: "install claude", docs: ""),
            ToolRow(name: "codex", found: true, install: nil, docs: ""),
        ]
        XCTAssertEqual(ChatAgent.claudeCode.installCommand(in: tools), "install claude")
        XCTAssertNil(ChatAgent.codex.installCommand(in: tools))
        XCTAssertNil(ChatAgent.claudeCode.installCommand(in: []))
    }

    func testACopySaysWhyItsDeviceIsAway() {
        func text(_ link: DeviceLink, mayUse: Bool? = true, newer: Bool = false) -> String {
            row(link, newer: newer).copyNote(DeviceReach(link: link, mayUse: mayUse))
        }
        XCTAssertEqual(text(.online), "A copy. Server runs this chat.")
        XCTAssertEqual(text(.offline), "A copy. Server is offline.")
        XCTAssertEqual(text(.connecting), "A copy. Connecting to Server…")
        XCTAssertEqual(text(.online, mayUse: false), "A copy. Server doesn't allow this Mac.")
        XCTAssertEqual(text(.updateNeeded), "A copy. Server needs an update.")
        XCTAssertEqual(text(.updateNeeded, newer: true), "A copy. This Mac needs an update to sync with Server.")
        XCTAssertEqual(row(.offline).named("Attic").copyNote(.offline), "A copy. Attic is offline.")
    }

    private func row(_ link: DeviceLink, newer: Bool = false) -> DeviceRow {
        DeviceRow(id: "id", name: "Server", hasScreen: false, link: link, appVersion: nil, newer: newer, syncsThrough: nil)
    }

    // MARK: The user check and the link

    func testTheFakeCheckWorksOnlyInAnIsolatedProfile() async {
        XCTAssertNil(FakeUserCheck(environment: ["AITVARAS_FAKE_USER_CHECK": "confirm"]))
        XCTAssertNil(FakeUserCheck(environment: ["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS": "1"]))
        XCTAssertTrue(SystemUserCheck.forApp(environment: ["AITVARAS_FAKE_USER_CHECK": "confirm"]) is SystemUserCheck)
        let fake = SystemUserCheck.forApp(environment: [
            "AITVARAS_FAKE_USER_CHECK": "confirm", "AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS": "1",
        ])
        let answer = await fake.confirm("")
        XCTAssertEqual(answer, .confirmed)
    }

    func testTheLinkIsCopiedAsASecretAndCountsDown() {
        let board = NSPasteboard(name: .init("aitvaras-test-\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        PairingCode.copy("aitvaras://pair/x", to: board)
        XCTAssertEqual(board.string(forType: .string), "aitvaras://pair/x")
        XCTAssertTrue(board.types?.contains(.init("org.nspasteboard.ConcealedType")) == true)
        XCTAssertNotNil(PairingCode.image("aitvaras://pair/x"))
        let now = Date(timeIntervalSince1970: 1000)
        XCTAssertEqual(PairingCode.left(until: 1_582_000, now: now), "9:42 left")
        XCTAssertEqual(PairingCode.left(until: 5, now: now), "0:00 left")
    }
}
