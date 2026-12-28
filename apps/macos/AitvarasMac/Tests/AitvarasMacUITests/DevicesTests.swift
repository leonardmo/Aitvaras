import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// This Mac and other devices (#146) against the real core: the device key
/// from the app's key store, pairing, and where chats run. Screens served
/// by a real server are covered in the core's `remote` and
/// `remote_signin` suites; these check the app's half.
@MainActor
final class DevicesTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!
    private let check = TestUserCheck()

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-devices-\(UUID().uuidString)", isDirectory: true)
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
            notifier: MacNotifier(enabled: false), agentsEnabled: false, userCheck: check)
        await session.firstContent(within: .seconds(10))
        return session
    }

    private var peers: URL { directory.appendingPathComponent("peers.json") }

    private func connect(_ session: AppSession, keys: DeviceKeyStore) async {
        await session.connectDevices(keys: keys, peersFile: peers, name: "Test Mac", version: "0.0.0")
    }

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    /// The key comes from the app's store and stays: reconnecting with the
    /// same store is the same device.
    func testTheDeviceKeyComesFromTheKeyStoreAndStays() async throws {
        let keys = MemoryKeyStore()
        await connect(session, keys: keys)
        let id = try XCTUnwrap(session.deviceId, session.devicesProblem ?? "")
        XCTAssertEqual(id.count, 64)
        XCTAssertNil(session.devicesProblem)
        XCTAssertTrue(session.devices.isEmpty)

        await session.close()
        session = try await open()
        await connect(session, keys: keys)
        XCTAssertEqual(session.deviceId, id)

        // A new store is a new device.
        await session.close()
        let other = try await open()
        await connect(other, keys: MemoryKeyStore())
        XCTAssertNotEqual(other.deviceId, id)
        await other.close()
    }

    /// A locked Keychain shows on the Devices page; local chats still work
    /// and pairing says why it can't.
    func testALockedKeychainSaysSoAndLocalWorkGoesOn() async throws {
        let keys = MemoryKeyStore()
        keys.refuses = true
        await connect(session, keys: keys)
        XCTAssertNil(session.deviceId)
        let problem = try XCTUnwrap(session.devicesProblem)
        XCTAssertTrue(problem.contains("locked"), problem)

        let paired = await session.pair(link: "aitvaras://pair/whatever")
        XCTAssertEqual(paired, .failed)
        XCTAssertEqual(session.lastError, problem)

        try await until("General") { session.generalProjectId != nil }
        let started = await session.startChat(in: nil, agent: .codex, text: "Still works")
        XCTAssertTrue(started)
    }

    /// Garbage and empty links pair nothing and write no peer.
    func testABadPairingLinkPairsNothing() async throws {
        await connect(session, keys: MemoryKeyStore())
        let empty = await session.pair(link: "   ")
        XCTAssertEqual(empty, .cancelled)
        XCTAssertTrue(check.asked.isEmpty, "nothing to confirm")
        XCTAssertNil(session.lastError, "an empty field isn't an error")

        let paired = await session.pair(link: "https://example.invalid/not-a-pairing-link")
        XCTAssertEqual(paired, .failed)
        XCTAssertEqual(session.lastError, "That isn't a pairing link.")
        XCTAssertTrue(session.devices.isEmpty)
        let written = (try? String(contentsOf: peers, encoding: .utf8)) ?? ""
        XCTAssertFalse(written.contains("example.invalid"))
    }

    /// A chat on a device that isn't paired opens nothing.
    func testAChatOnAnUnknownDeviceOpensNothing() async throws {
        await connect(session, keys: MemoryKeyStore())
        let stranger = String(repeating: "ab", count: 32)
        session.select(.chat("some-chat", on: .device(stranger)))
        XCTAssertNil(session.openChat)
        XCTAssertNotNil(session.lastError)
        let started = await session.startChat(in: nil, on: .device(stranger), agent: .codex, text: "Hi")
        XCTAssertFalse(started)
    }

    /// A device that isn't paired offers no models, and a model change for
    /// a chat there goes nowhere (#282).
    func testAnUnknownDeviceOffersNoModels() async throws {
        await connect(session, keys: MemoryKeyStore())
        let stranger = String(repeating: "ab", count: 32)
        XCTAssertTrue(session.agentModels(on: .device(stranger)).isEmpty)
        let started = await session.startChat(
            in: nil, on: .device(stranger), agent: .claudeCode, text: "Hi", model: "big", effort: "high")
        XCTAssertFalse(started)
    }

    /// Where a new chat runs (devices-and-sync.md, "Until #162"): this Mac unless only
    /// other devices have the project's folder; a choice when several do.
    func testWhereANewChatRuns() {
        let server = Place.device("server")
        XCTAssertEqual(AppSession.places(macHasFolder: false, isGeneral: false, others: []), [.mac])
        XCTAssertEqual(AppSession.places(macHasFolder: false, isGeneral: false, others: [server]), [server])
        XCTAssertEqual(AppSession.places(macHasFolder: true, isGeneral: false, others: [server]), [.mac, server])
        XCTAssertEqual(AppSession.places(macHasFolder: false, isGeneral: true, others: [server]), [.mac, server])
        XCTAssertEqual(AppSession.places(macHasFolder: true, isGeneral: false, others: []), [.mac])
    }

    /// projects.md, "New chats run on".
    func testANewChatStartsOnThisMacOrWhereTheProjectWasCreated() {
        let server = Place.device("server"), laptop = Place.device("laptop")
        func start(_ offered: [Place], createdOn: Place?, without: [Place] = []) -> Place {
            AppSession.defaultPlace(offered: offered, createdOn: createdOn) { !without.contains($0) }
        }
        XCTAssertEqual(start([.mac, server], createdOn: server), .mac)
        XCTAssertEqual(start([server, laptop], createdOn: laptop), laptop)
        XCTAssertEqual(start([.mac, server, laptop], createdOn: laptop, without: [.mac]), laptop)
        XCTAssertEqual(start([server, laptop], createdOn: laptop, without: [laptop]), server)
        XCTAssertEqual(start([server, laptop], createdOn: nil), server)
        XCTAssertEqual(start([.mac], createdOn: laptop), .mac)
    }

    /// Without paired devices, every project's chats run on this Mac.
    func testWithoutDevicesEverythingRunsHere() async throws {
        try await until("General") { session.generalProjectId != nil }
        XCTAssertEqual(session.places(for: nil), [.mac])
        session.createProject(named: "Garden")
        try await until("the project") { session.projects.rows.count == 2 }
        XCTAssertEqual(session.places(for: session.projects.rows[1].id), [.mac])
        XCTAssertEqual(session.name(of: .mac), "This Mac")
    }

    /// A project's storage and "New chats run on" (#162): set from the Mac,
    /// shown on its row, and only ever naming this Mac or a paired device.
    func testStorageAndRunsOnChooseWhereChatsRun() async throws {
        await connect(session, keys: MemoryKeyStore())
        let me = try XCTUnwrap(session.deviceId)
        session.createProject(named: "Garden")
        try await until("the project") { session.projects.rows.count == 2 }
        let garden = session.projects.rows[1].id
        XCTAssertEqual(session.projects.rows[1].storage, .linkedFolder)
        XCTAssertEqual(session.projects.rows[1].runsOn, .thisDevice)

        session.setStorage(.oneDevice(device: me), for: garden)
        try await until("one device") { session.projects.rows[1].storage == .oneDevice(device: me) }
        XCTAssertEqual(session.places(for: garden), [.mac])
        session.setRunsOn(.device(device: me), for: garden)
        try await until("runs on") { session.projects.rows[1].runsOn == .device(device: me) }
        XCTAssertEqual(session.defaultPlace(for: garden), .mac)

        // A device that isn't paired is refused, and nothing changes.
        let stranger = String(repeating: "ab", count: 32)
        session.setStorage(.oneDevice(device: stranger), for: garden)
        try await until("the refusal") { session.lastError != nil }
        XCTAssertEqual(session.projects.rows[1].storage, .oneDevice(device: me))
        XCTAssertTrue(session.moveTargets(from: .mac).isEmpty, "no paired device to move to")
    }

    /// A relay or its problem lasts only while its sign-in is under way: a
    /// later click on a sign-in whose listener ended binds again.
    func testRelaysEndWithTheirSignIn() {
        var relays = SignInRelays()
        relays.started("a")
        relays.listening("a")
        relays.started("b")
        relays.failed("b", "Port 49152 is taken on this Mac.")
        relays.started("c")
        XCTAssertEqual(relays.relaying, ["a", "c"])
        XCTAssertEqual(relays.problems.keys.sorted(), ["b"])

        // "a" ended, "b" still waits, "c" is gone from the device's page.
        relays.keep(only: [row("a", .signedIn), row("b", .waiting)])
        XCTAssertEqual(relays.relaying, [])
        XCTAssertEqual(relays.problems.keys.sorted(), ["b"])

        relays.keep(only: [row("b", .expired)])
        XCTAssertEqual(relays, SignInRelays())

        // A successful retry clears the earlier problem.
        relays.failed("d", "taken")
        relays.started("d")
        relays.listening("d")
        XCTAssertEqual(relays.relaying, ["d"])
        XCTAssertTrue(relays.problems.isEmpty)
    }

    private func row(_ id: String, _ stage: LoginStage) -> LoginRow {
        let base = login(relays: true, acceptsCode: true)
        return LoginRow(
            id: id, cli: base.cli, title: base.title, stage: stage, link: base.link,
            linkHost: base.linkHost, fallbackLink: base.fallbackLink, deviceCode: nil,
            relaysCallback: true, acceptsCode: true, callbackPort: base.callbackPort,
            message: nil, expiresMs: 0)
    }

    private func login(relays: Bool, acceptsCode: Bool) -> LoginRow {
        LoginRow(
            id: "l1", cli: .claudeCode, title: "Claude Code", stage: .waiting,
            link: "https://claude.example.org/oauth", linkHost: "claude.example.org",
            fallbackLink: acceptsCode ? "https://claude.example.org/code" : nil,
            deviceCode: nil, relaysCallback: relays, acceptsCode: acceptsCode,
            callbackPort: relays ? 49152 : nil, message: nil, expiresMs: 0)
    }

    func testACardNamesItsPlaceOnce() {
        XCTAssertEqual(ApprovalCardBox.place(project: nil, device: "Home server"), "Home server")
        XCTAssertEqual(ApprovalCardBox.place(project: "Website", device: "Home server"), "Website on Home server")
        XCTAssertEqual(ApprovalCardBox.place(project: "Website", device: nil), "Website")
        XCTAssertNil(ApprovalCardBox.place(project: nil, device: nil))
    }

    /// Each account's row shows its own sign-in in progress or why its last
    /// one failed; what was cancelled or done leaves nothing behind.
    func testARowShowsOnlyItsOwnSignIn() {
        let first = SignInSpot(place: .mac, cli: .claudeCode, account: "claude")
        let work = SignInSpot(place: .mac, cli: .claudeCode, account: "claude@work")
        let codex = SignInSpot(place: .mac, cli: .codex, account: "codex")
        func shown(
            _ spot: SignInSpot, _ logins: [LoginRow], state: SignInState = .signedOut,
            unchecked: String? = nil, unlisted: String? = nil, problem: SignInProblem? = nil
        ) -> AccountSignIn {
            AccountSignIn(
                spot, state: state, unchecked: unchecked, unlisted: unlisted, logins: logins, problem: problem)
        }
        func login(_ id: String, _ stage: LoginStage, account: String? = nil, message: String? = nil) -> LoginRow {
            var row = row(id, stage)
            row.account = account
            row.message = message
            return row
        }
        // A sign-in that names no account is the first one's.
        let open = login("a", .waiting)
        XCTAssertEqual(shown(first, [open]), AccountSignIn(login: open))
        XCTAssertEqual(shown(work, [open]), AccountSignIn())
        XCTAssertEqual(shown(codex, [open]), AccountSignIn())
        XCTAssertEqual(first, SignInSpot(place: .mac, cli: .claudeCode, account: nil))
        XCTAssertNotEqual(first, SignInSpot(place: .device("x"), cli: .claudeCode, account: nil))

        // No history: an older device may still send one.
        let past = [
            login("b", .failed, account: "claude@work", message: "Old"),
            login("c", .cancelled, account: "claude@work", message: "Denied"),
        ]
        XCTAssertEqual(shown(work, past), AccountSignIn())
        XCTAssertEqual(shown(work, [login("d", .signedIn, account: "claude@work")]), AccountSignIn())
        let failed = [login("e", .failed, account: "claude@work", message: "It has no folder.")]
        XCTAssertEqual(shown(work, failed), AccountSignIn(problem: "It has no folder."))
        XCTAssertNotNil(shown(work, [login("f", .expired, account: "claude@work")]).problem)
        // Signed in another way since.
        XCTAssertEqual(shown(work, failed, state: .signedIn, problem: SignInProblem(text: "x")), AccountSignIn())
        // A refused code shows with the sign-in that goes on.
        let refused = SignInProblem(text: "No.", login: open.id)
        XCTAssertEqual(shown(first, [open], problem: refused), AccountSignIn(login: open, problem: "No."))
        // It ends with that sign-in, and never hides why that one failed.
        let done = [login(open.id, .signedIn)]
        XCTAssertEqual(shown(first, done, state: .unknown, problem: refused), AccountSignIn())
        XCTAssertEqual(shown(first, done, problem: refused), AccountSignIn())
        let broken = [login(open.id, .failed, message: "The browser said no.")]
        XCTAssertEqual(shown(first, broken, problem: refused).problem, "The browser said no.")
        XCTAssertEqual(
            shown(work, failed, problem: SignInProblem(text: "Not reachable", after: "e")).problem, "Not reachable")
        // The device can't tell: its reason, and Try Again checks again. A
        // sign-in in progress goes first.
        let unchecked = AccountSignIn(problem: "No folder.", checksAgain: true)
        XCTAssertEqual(shown(work, [], state: .unknown, unchecked: "No folder."), unchecked)
        XCTAssertEqual(shown(work, failed, state: .unknown, unchecked: "No folder."), unchecked)
        XCTAssertEqual(
            shown(first, [open], state: .unknown, unchecked: "No folder."), AccountSignIn(login: open))
        XCTAssertFalse(shown(work, failed).checksAgain)
        // Signed in, but its models couldn't be read.
        XCTAssertEqual(
            shown(work, [], state: .signedIn, unlisted: "No list."),
            AccountSignIn(problem: "No list.", checksAgain: true))
        XCTAssertEqual(shown(work, [], unlisted: "No list."), AccountSignIn(), "signed out is the reason then")
        // The answer was only late: the sign-in came through, and what
        // became of it counts.
        let late = SignInProblem(text: "Not reachable")
        XCTAssertEqual(shown(first, [], problem: late).problem, "Not reachable")
        XCTAssertEqual(shown(first, [open], problem: late), AccountSignIn(login: open))
        XCTAssertEqual(shown(first, broken, problem: late).problem, "The browser said no.")
        XCTAssertEqual(shown(first, [login("g", .cancelled)], problem: late), AccountSignIn())
    }

    /// The row names the site its button opens.
    func testTheCodeRouteNamesItsOwnSite() {
        var login = login(relays: true, acceptsCode: true)
        login.fallbackLink = "https://code.example.org/device"
        XCTAssertEqual(login.site(forCode: false), "claude.example.org")
        XCTAssertEqual(login.site(forCode: true), "code.example.org")
        login.fallbackLink = nil
        XCTAssertEqual(login.site(forCode: true), "claude.example.org")
        login.link = nil
        XCTAssertNil(login.site(forCode: false))
    }

    /// A sign-in that can't even be asked for says so in its row, not in a
    /// banner elsewhere, and can be tried again.
    func testASignInThatCantStartSaysSoInItsRow() async throws {
        let spot = SignInSpot(place: .mac, cli: .codex, account: "codex@gone")
        for _ in 0..<2 {
            session.signIn(.codex, account: "codex@gone", on: .mac)
            XCTAssertNil(session.signInProblems[spot])
            XCTAssertTrue(session.signInsStarting.contains(spot))
            try await until("the reason") { session.signInProblems[spot] != nil }
            XCTAssertFalse(session.signInsStarting.contains(spot))
        }
        XCTAssertNil(session.lastError)
        await session.pasteCode("123", for: row("gone", .waiting), at: spot)
        XCTAssertNotNil(session.signInProblems[spot])
        XCTAssertNil(session.lastError)
    }

    /// A taken callback port: the card says why, offers no dead link and
    /// opens the code route.
    func testATakenPortSwitchesTheCardToTheCode() {
        let problem = "Port 49152 is taken on this Mac."
        let blocked = SignInCardLayout(login: login(relays: true, acceptsCode: true), relayProblem: problem)
        XCTAssertEqual(blocked.problem, problem)
        XCTAssertFalse(blocked.offersBrowser)
        XCTAssertTrue(blocked.codeOpen)

        let fine = SignInCardLayout(login: login(relays: true, acceptsCode: true), relayProblem: nil)
        XCTAssertNil(fine.problem)
        XCTAssertTrue(fine.offersBrowser)
        XCTAssertFalse(fine.codeOpen)

        // A device-code login doesn't relay: a stale problem changes nothing.
        let device = SignInCardLayout(login: login(relays: false, acceptsCode: false), relayProblem: problem)
        XCTAssertTrue(device.offersBrowser)
        XCTAssertNil(device.problem)

        // No code route yet (the code link hasn't arrived): the card keeps
        // the browser button as a retry instead of a dead end.
        let noCode = SignInCardLayout(login: login(relays: true, acceptsCode: false), relayProblem: problem)
        XCTAssertEqual(noCode.problem, problem)
        XCTAssertTrue(noCode.offersBrowser)
        XCTAssertFalse(noCode.codeOpen)
    }
}
