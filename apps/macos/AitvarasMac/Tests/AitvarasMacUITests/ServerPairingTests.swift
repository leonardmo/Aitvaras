import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// The app's session against a real `aitvarasd` process: pairing by link,
/// the server's screens, its folder picker, and a restart. Opt-in, because
/// it needs the server binary: `AITVARASD_BIN=core/target/debug/aitvarasd`.
/// The server runs with a temporary home and state directory.
@MainActor
final class ServerPairingTests: XCTestCase {
    private var directory: URL!
    private var server: Process?
    private var session: AppSession?

    override func setUp() async throws {
        guard let binary = ProcessInfo.processInfo.environment["AITVARASD_BIN"], !binary.isEmpty else {
            throw XCTSkip("set AITVARASD_BIN to run against a real aitvarasd")
        }
        _ = NSApplication.shared
        // Short: the server's control socket path must fit in `sun_path`.
        directory = URL(fileURLWithPath: "/tmp/aitv-\(UUID().uuidString.prefix(8))", isDirectory: true)
        for sub in ["home", "state", "mac"] {
            try FileManager.default.createDirectory(
                at: directory.appendingPathComponent(sub), withIntermediateDirectories: true)
        }
        let log = directory.appendingPathComponent("server.log")
        FileManager.default.createFile(atPath: log.path, contents: nil)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: binary)
        var environment = ProcessInfo.processInfo.environment
        environment["HOME"] = directory.appendingPathComponent("home").path
        environment["AITVARASD_STATE_DIR"] = directory.appendingPathComponent("state").path
        environment["NO_COLOR"] = "1"
        process.environment = environment
        let handle = try FileHandle(forWritingTo: log)
        process.standardOutput = handle
        process.standardError = handle
        try process.run()
        server = process
    }

    override func tearDown() async throws {
        await session?.close()
        session = nil
        server?.terminate()
        server?.waitUntilExit()
        if let directory { try? FileManager.default.removeItem(at: directory) }
    }

    private func open() async throws -> AppSession {
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("mac/core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        await session.firstContent(within: .seconds(10))
        return session
    }

    private func connect(_ session: AppSession, _ keys: DeviceKeyStore) async {
        await session.connectDevices(
            keys: keys, peersFile: directory.appendingPathComponent("mac/peers.json"),
            name: "Test Mac", version: "0.1.0")
    }

    private func until(_ what: String, timeout: Duration = .seconds(30), _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            guard ContinuousClock.now < deadline else {
                // What the Mac saw and the server's last lines (no QR art).
                let log = (try? String(contentsOf: directory.appendingPathComponent("server.log"), encoding: .utf8)) ?? ""
                let lines = log.split(separator: "\n").filter { !$0.contains("█") && !$0.contains("▀") }
                print("devices:", session?.devices.map { "\($0.row)" } ?? [], session?.devicesProblem ?? "")
                print("server log:\n" + lines.suffix(25).joined(separator: "\n"))
                XCTFail("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    /// The pairing link the server logs on first start.
    private func pairingLink() async throws -> String {
        let log = directory.appendingPathComponent("server.log")
        var link: String?
        try await until("the pairing link") {
            let text = (try? String(contentsOf: log, encoding: .utf8)) ?? ""
            let stripped = text.replacingOccurrences(
                of: "\u{1B}\\[[0-9;]*m", with: "", options: .regularExpression)
            link = stripped.firstMatch(of: /aitvaras-pair:[A-Za-z0-9:_\-]+/).map { String($0.output) }
            return link != nil
        }
        return try XCTUnwrap(link)
    }

    func testTheMacPairsWithAServerAndUsesItsScreens() async throws {
        let keys = MemoryKeyStore()
        let session = try await open()
        self.session = session
        await connect(session, keys)
        XCTAssertNotNil(session.deviceId, session.devicesProblem ?? "")

        // Pairing by the logged link.
        let paired = await session.pair(link: try await pairingLink())
        XCTAssertTrue(paired, session.lastError ?? "")
        try await until("the server online") { session.devices.first?.isOnline == true }
        let server = try XCTUnwrap(session.devices.first)

        // Its own page: the agent CLIs it checked for.
        try await until("the device page") { server.details != nil }
        XCTAssertEqual(server.details?.clis.count, 3)

        // Projects sync: one made on the Mac shows on the server.
        session.createProject(named: "Garden")
        try await until("the project on the Mac") { session.projects.rows.count == 2 }
        let garden = session.projects.rows[1].id
        try await until("the project on the server") {
            server.projects.rows.contains { $0.id == garden }
        }
        XCTAssertEqual(session.places(for: garden), [.mac], "no folder anywhere yet")

        // The server's folder picker starts in its (temporary) home.
        let home = await session.listFolder(nil, on: .device(server.id), hidden: false)
        XCTAssertEqual(
            home.map { URL(fileURLWithPath: $0.home).resolvingSymlinksInPath().path },
            directory.appendingPathComponent("home").resolvingSymlinksInPath().path)

        // The default folder is created there and used; chats then run there.
        session.createDefaultFolder(for: garden, on: server)
        try await until("the server's folder") { server.folder(for: garden) != nil }
        let folder = try XCTUnwrap(server.folder(for: garden))
        XCTAssertTrue(folder.hasSuffix("Aitvaras/Projects/Garden"), folder)
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder))
        XCTAssertNil(session.projects.rows[1].folder, "the Mac's folder is its own")
        XCTAssertEqual(session.places(for: garden), [.device(server.id)])
        XCTAssertNil(session.lastError)

        // A restart with the same key reconnects without pairing again.
        await session.close()
        let again = try await open()
        self.session = again
        await connect(again, keys)
        try await until("the server online again") { again.devices.first?.isOnline == true }
        XCTAssertEqual(again.devices.first?.id, server.id)

        // Unpairing removes it.
        again.unpair(try XCTUnwrap(again.devices.first))
        try await until("the server gone") { again.devices.isEmpty }
    }
}
