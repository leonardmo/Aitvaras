import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Answers like Claude Code, signed in, and says back what the user wrote. So
/// a chat gets the command a test wants, without anyone's login.
private let echoingClaude = #"""
    #!/usr/bin/perl
    use strict; use warnings; use JSON::PP; $| = 1;
    my $first = join " ", grep { defined } @ARGV[0, 1];
    if ($first eq "--version") { print "2.1.400 (Claude Code)\n"; exit 0 }
    if ($first eq "auth status") { print "{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}\n"; exit 0 }
    exit 2 unless grep { $_ eq "stream-json" } @ARGV;
    my ($json, $n, $session) = (JSON::PP->new->utf8, 0, "00000000-0000-4000-8000-000000000002");
    sub out { print $json->encode({ session_id => $session, @_ }), "\n" }
    # It ends when its stdin closes, or by itself.
    alarm 600;
    while (my $line = <STDIN>) {
        my $in = eval { $json->decode($line) } or next;
        if ($in->{type} eq "control_request") {
            my $kind = $in->{request}{subtype};
            my $answer = $kind eq "mcp_status" ? { mcpServers => [] } : {};
            out(type => "control_response", response => { subtype => "success", request_id => $in->{request_id}, response => $answer });
        } elsif ($in->{type} eq "user") {
            my $said = $in->{message}{content};
            $said = join "\n", map { $_->{text} // "" } @$said if ref $said;
            $n++;
            out(type => "system", subtype => "init", apiKeySource => "none", tools => [], skills => [], slash_commands => [],
                mcp_servers => [], model => "claude-haiku-5-5", claude_code_version => "2.1.400");
            out(%$in, isReplay => JSON::PP::true, parent_tool_use_id => undef);
            out(type => "assistant", parent_tool_use_id => undef, uuid => "00000000-0000-4000-8000-1$n",
                message => { id => "msg_$n", role => "assistant", type => "message", model => "claude-haiku-5-5",
                    content => [{ type => "text", text => $said }], usage => { input_tokens => 1, output_tokens => 1 } });
            out(type => "result", subtype => "success", is_error => JSON::PP::false, num_turns => 1, result => $said,
                stop_reason => "end_turn", duration_ms => 1, usage => { input_tokens => 1, output_tokens => 1 });
        }
    }
    """#

/// The app's session against a real `aitvarasd` process: pairing by link,
/// the server's screens, its folder picker, and a restart. Opt-in, because
/// it needs the server binary: `AITVARASD_BIN=core/target/debug/aitvarasd`.
/// The server runs with a temporary home and state directory.
@MainActor
final class ServerPairingTests: XCTestCase {
    private var directory: URL!
    private var server: Process?
    private var binary = ""
    private var session: AppSession?
    /// More Macs in the same test, closed at the end.
    private var others: [AppSession] = []

    override func setUp() async throws {
        guard let binary = ProcessInfo.processInfo.environment["AITVARASD_BIN"], !binary.isEmpty else {
            throw XCTSkip("set AITVARASD_BIN to run against a real aitvarasd")
        }
        self.binary = binary
        _ = NSApplication.shared
        // Short: the server's control socket path must fit in `sun_path`.
        directory = URL(fileURLWithPath: "/tmp/aitv-\(UUID().uuidString.prefix(8))", isDirectory: true)
        for sub in ["home", "state", "mac", "mac2"] {
            try FileManager.default.createDirectory(
                at: directory.appendingPathComponent(sub), withIntermediateDirectories: true)
        }
        // An agent that needs no login, for the tests that have an answer.
        let bin = directory.appendingPathComponent("home/bin", isDirectory: true)
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        let claude = bin.appendingPathComponent("claude")
        try Data(echoingClaude.utf8).write(to: claude)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: claude.path)
        FileManager.default.createFile(
            atPath: directory.appendingPathComponent("server.log").path, contents: nil)
        try startServer()
    }

    private func startServer() throws {
        let home = directory.appendingPathComponent("home").path
        let process = Process()
        process.executableURL = URL(fileURLWithPath: binary)
        var environment = ProcessInfo.processInfo.environment
        environment["HOME"] = home
        environment["PATH"] = "\(home)/bin:/usr/bin:/bin"
        environment["AITVARASD_STATE_DIR"] = directory.appendingPathComponent("state").path
        environment["NO_COLOR"] = "1"
        process.environment = environment
        let handle = try FileHandle(forWritingTo: directory.appendingPathComponent("server.log"))
        try handle.seekToEnd()
        process.standardOutput = handle
        process.standardError = handle
        try process.run()
        server = process
    }

    override func tearDown() async throws {
        await session?.close()
        session = nil
        for other in others { await other.close() }
        others = []
        server?.terminate()
        server?.waitUntilExit()
        if let directory { try? FileManager.default.removeItem(at: directory) }
    }

    private func open(_ folder: String = "mac") async throws -> AppSession {
        let session = try await AppSession.open(
            database: directory.appendingPathComponent("\(folder)/core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false,
            userCheck: TestUserCheck())
        await session.firstContent(within: .seconds(10))
        return session
    }

    private func connect(
        _ session: AppSession, _ keys: DeviceKeyStore, folder: String = "mac", name: String = "Test Mac"
    ) async {
        await session.connectDevices(
            keys: keys, peersFile: directory.appendingPathComponent("\(folder)/peers.json"),
            name: name, version: "0.1.0")
    }

    /// A new pairing link from the running server (`aitvarasd pair`).
    private func newPairingLink() throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: binary)
        process.arguments = ["pair"]
        var environment = ProcessInfo.processInfo.environment
        environment["HOME"] = directory.appendingPathComponent("home").path
        environment["AITVARASD_STATE_DIR"] = directory.appendingPathComponent("state").path
        environment["NO_COLOR"] = "1"
        process.environment = environment
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        let output = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        return try XCTUnwrap(output.firstMatch(of: /aitvaras-pair:[A-Za-z0-9:_\-]+/).map { String($0.output) })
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
        XCTAssertEqual(paired, .paired, session.lastError ?? "")
        try await until("the server online") { session.devices.first?.isOnline == true }
        let server = try XCTUnwrap(session.devices.first)

        // Being let in isn't being allowed (D35): its page has only the
        // switch, and no chat can go there.
        try await until("the switch") { server.details?.access.isEmpty == false }
        let place = Place.device(server.id)
        XCTAssertTrue(server.isBlocked)
        XCTAssertEqual(server.details?.clis.count, 0)
        XCTAssertEqual(session.blockedDevices.map(\.id), [server.id])
        let refused = await session.startChat(in: nil, on: place, agent: .claudeCode, text: "Not yet")
        XCTAssertFalse(refused)
        XCTAssertNotNil(session.lastError)
        session.lastError = nil

        // The user says yes, with the system's check; then its page is
        // there: the agent CLIs it checked for.
        let row = try XCTUnwrap(server.details?.access.first { $0.device == session.deviceId })
        XCTAssertTrue(row.canAllow, "no other device has a screen")
        await session.setAccess(row, allowed: true, on: place)
        XCTAssertNil(session.lastError)
        try await until("the device page") { server.takesChats && server.details?.clis.count == 4 }
        XCTAssertEqual(session.blockedDevices.map(\.id), [])

        // Projects sync: one made on the Mac shows on the server.
        session.createProject(named: "Garden")
        try await until("the project on the Mac") { session.projects.rows.count == 2 }
        let garden = session.projects.rows[1].id
        try await until("the project on the server") {
            server.projects.rows.contains { $0.id == garden }
        }
        XCTAssertEqual(session.places(for: garden), [.mac], "no folder anywhere yet")

        // A key given to the server goes there and nowhere else.
        let tracker = try await session.core.addMcpServer(input: McpServerInput(
            name: "tracker", kind: .http, target: "https://127.0.0.1:9/mcp", args: [],
            settings: [McpSettingInput(name: "Authorization", value: nil)], runsLocallyOnly: false, allProjects: true))
        let settings = session.settings
        try await until("the MCP server") { settings.mcpServers.rows.contains { $0.id == tracker } }
        let mcp = try XCTUnwrap(settings.mcpServers.rows.first { $0.id == tracker })
        var given = false
        for _ in 0..<100 where !given {
            given = (try? await settings.replaceSecret(
                "Authorization", of: mcp, with: "example-key", on: server.id, among: session.devices)) != nil
            // Not synced there yet.
            if !given { try await Task.sleep(for: .milliseconds(50)) }
        }
        XCTAssertTrue(given)
        XCTAssertTrue(settings.connecting.isEmpty, "this Mac tries nothing with it")
        try await session.core.deleteMcpServer(serverId: tracker)

        // So does its first one: the server asks the MCP server itself, and
        // without an answer no key is kept and no device names one.
        let keyless = try await session.core.addMcpServer(input: McpServerInput(
            name: "wiki", kind: .http, target: "https://127.0.0.1:9/mcp", args: [],
            settings: [], runsLocallyOnly: false, allProjects: true))
        try await until("the server without a key") { settings.mcpServers.rows.contains { $0.id == keyless } }
        let wiki = try XCTUnwrap(settings.mcpServers.rows.first { $0.id == keyless })
        XCTAssertTrue(settings.takesFirstKey(wiki))
        var said = ""
        for _ in 0..<100 where !said.contains("couldn't find out") {
            do {
                try await settings.replaceSecret(
                    nil, of: wiki, with: "example-key", on: server.id, among: session.devices)
                return XCTFail("nobody knows whether it has a sign-in")
            } catch { said = AppSession.describe(error) }
            // Not synced there yet.
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertTrue(said.contains("couldn't find out"), said)
        XCTAssertTrue(settings.connecting.isEmpty, "this Mac tries nothing with it")
        XCTAssertEqual(settings.mcpServers.rows.first { $0.id == keyless }?.secretSettings, [])
        try await session.core.deleteMcpServer(serverId: keyless)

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

        // A chat there says so on this Mac when it ends.
        var posted: [(NotificationRequest, SidebarSelection)] = []
        session.notifier.posted = { posted.append(($0, $1)) }
        let started = await session.startChat(in: garden, on: place, agent: .claudeCode, text: "Plant tomatoes")
        XCTAssertTrue(started, session.lastError ?? "")
        try await until("the notification") { !posted.isEmpty }
        XCTAssertEqual(posted.first?.0.body, "Finished on \(server.name)")
        XCTAssertEqual(posted.first?.1.isChat, true)
        session.lastError = nil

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

    /// The Mac and a server it may use, which has a project "Garden" with a
    /// folder.
    private func gardenOnTheServer() async throws -> (AppSession, PairedDevice, garden: String) {
        let session = try await open()
        self.session = session
        await connect(session, MemoryKeyStore())
        let paired = await session.pair(link: try await pairingLink())
        XCTAssertEqual(paired, .paired, session.lastError ?? "")
        try await until("the switch") { session.devices.first?.details?.access.isEmpty == false }
        let server = try XCTUnwrap(session.devices.first)
        let row = try XCTUnwrap(server.details?.access.first { $0.device == session.deviceId })
        await session.setAccess(row, allowed: true, on: .device(server.id))
        try await until("the server allowed") { server.takesChats }
        session.createProject(named: "Garden")
        try await until("the project") { session.projects.rows.count == 2 }
        let garden = session.projects.rows[1].id
        try await until("the project on the server") { server.projects.rows.contains { $0.id == garden } }
        session.createDefaultFolder(for: garden, on: server)
        try await until("the folder") { server.folder(for: garden) != nil }
        return (session, server, garden)
    }

    /// The server's log, build caches and allowed commands from this Mac
    /// (pages.md, "Activity" and "Builds"), and what they say once it is away.
    func testTheServerIsLookedAfterFromHere() async throws {
        let (session, server, garden) = try await gardenOnTheServer()
        let place = Place.device(server.id)
        XCTAssertEqual(session.devicesWithLog.map(\.id), [server.id])
        XCTAssertNil(server.logNote)
        XCTAssertTrue(server.takesUpkeep)

        // An allowed command belongs to the server's folder, and syncs back.
        XCTAssertEqual(session.placesForCommands(in: garden), [place], "this Mac has no folder for it")
        do {
            try await session.allowCommand("npm test && id", in: garden, on: place)
            XCTFail("a compound command was added")
        } catch {}
        try await session.allowCommand("npm test", in: garden, on: place)
        try await until("the entry here") { session.settings.grants.rows.contains { $0.tool == "npm test" } }

        // Its log has that, and this Mac's stays its own.
        session.showLog(of: server.id)
        let log = try XCTUnwrap(session.deviceLog)
        try await until("the server's log") {
            log.list.window.rows.contains { $0.summary.contains("npm test") }
        }
        XCTAssertFalse(session.activity.window.rows.contains { $0.summary.contains("npm test") })
        let found = await session.search("npm", on: server)
        XCTAssertGreaterThan(found?.total ?? 0, 0)

        let caches = directory.appendingPathComponent("state/caches/\(garden)")
        try FileManager.default.createDirectory(at: caches, withIntermediateDirectories: true)
        try Data(count: 50_000).write(to: caches.appendingPathComponent("package"))
        let size = try await session.cacheSize(of: garden, on: place)
        XCTAssertGreaterThanOrEqual(size, 50_000)
        await session.clearCaches(of: garden, on: place)
        XCTAssertNil(session.lastError)
        let empty = try await session.cacheSize(of: garden, on: place)
        XCTAssertEqual(empty, 0)

        // Its old entries go only after a yes to the server's own card.
        XCTAssertTrue(server.logCanBeCleared)
        let clearing = session.clearing(on: place)
        XCTAssertTrue(session.clearing(on: place) === clearing, "it outlives its page")
        XCTAssertFalse(session.clearing(on: .mac) === clearing)
        for approved in [false, true] {
            let run = Task { await clearing.start(days: 7) }
            try await until("the card") { clearing.question != nil }
            let shown = try XCTUnwrap(clearing.question)
            XCTAssertTrue(shown.summary.contains("more than 7 days"), shown.summary)
            XCTAssertFalse(shown.summary.contains("this device"), shown.summary)
            XCTAssertNil(session.clearing(on: .mac).question)
            await clearing.answer(clear: approved)
            await run.value
            XCTAssertEqual(clearing.result, approved ? "No entries were old enough to clear." : nil)
            XCTAssertNil(clearing.question)
            XCTAssertFalse(clearing.busy)
        }
        try await until("the entry there") {
            log.list.window.rows.contains { $0.summary == "Cleared 0 entries older than 7 days" }
        }

        // An answer that doesn't arrive: a yes leaves the question, a no doesn't.
        let lost = Task { await clearing.start(days: 7) }
        try await until("the last card") { clearing.question != nil }
        self.server?.terminate()
        self.server?.waitUntilExit()
        try await until("the server away") { !server.isOnline }
        await clearing.answer(clear: true)
        XCTAssertNotNil(clearing.question)
        XCTAssertNotNil(clearing.result)
        await clearing.answer(clear: false)
        XCTAssertNil(clearing.question)
        XCTAssertNotNil(clearing.result)
        lost.cancel()
        do {
            _ = try await session.clearActivity(days: 7, on: place, listener: ClearActivityProbe { _, _ in })
            XCTFail("an offline server cleared its log")
        } catch {}
        XCTAssertEqual(server.logNote, "\(server.name) is offline.")
        XCTAssertEqual(session.placesForCommands(in: garden), [])
        do {
            try await session.allowCommand("npm run lint", in: garden, on: place)
            XCTFail("an offline server took a command")
        } catch {}

        session.unpair(server)
        try await until("the server gone") { session.devices.isEmpty }
        XCTAssertNil(session.deviceLog, "its log closes with it")
    }

    /// The Changes view of a chat on the server: read, committed, and
    /// discarded after its card there, and what it says once it is away
    /// (changes-and-worktrees.md, "Changes").
    func testTheChangesOfTheServersChats() async throws {
        let (session, server, garden) = try await gardenOnTheServer()
        let place = Place.device(server.id)
        let folder = URL(fileURLWithPath: try XCTUnwrap(server.folder(for: garden)))
        for arguments in [
            ["init", "-q", "-b", "main"], ["config", "user.name", "Test"], ["config", "user.email", "test@example.org"],
            ["commit", "-q", "--allow-empty", "-m", "Start"],
        ] { try git(arguments, in: folder) }
        try await session.core.setProjectStorage(projectId: garden, storage: .git)
        try await until("git on the server") { server.projects.rows.first { $0.id == garden }?.storage == .git }
        let started = await session.startChat(in: garden, on: place, agent: .claudeCode, text: "Add notes")
        XCTAssertTrue(started, session.lastError ?? "")
        let chat = try XCTUnwrap(session.openChat)
        try Data("hello\n".utf8).write(to: folder.appendingPathComponent("notes.txt"))

        session.showsChanges = true
        let model = try XCTUnwrap(session.changes)
        await model.refresh()
        XCTAssertEqual(model.files.map(\.path), ["notes.txt"], model.notice ?? "")
        XCTAssertEqual(model.diff.filter { $0.kind == .added }.map(\.text), ["hello"])
        model.message = "Add notes"
        await model.commit()
        XCTAssertFalse(model.failed, model.notice ?? "")
        XCTAssertEqual(try git(["log", "-1", "--format=%s|%an"], in: folder), "Add notes|Test")

        // Discard waits for the card on the server, answered from here.
        try Data("oops\n".utf8).write(to: folder.appendingPathComponent("notes.txt"))
        await model.refresh()
        let discard = Task { await model.discard() }
        try await until("its card") { session.allApprovals.contains { $0.place == place && $0.card.chat == chat.id } }
        let card = try XCTUnwrap(session.allApprovals.first { $0.card.chat == chat.id })
        session.approve(card, forProject: false)
        await discard.value
        XCTAssertFalse(model.failed, model.notice ?? "")
        XCTAssertEqual(try String(contentsOf: folder.appendingPathComponent("notes.txt"), encoding: .utf8), "hello\n")

        // The server goes away while a card waits. The
        // view, its step and the message stay for when it is back.
        try Data("more\n".utf8).write(to: folder.appendingPathComponent("notes.txt"))
        await model.refresh()
        model.message = "Half written"
        let waiting = Task { await model.discard() }
        try await until("its card") { session.allApprovals.contains { $0.place == place && $0.card.chat == chat.id } }
        // By now the server has said that it started. Before that, the same
        // start goes out again and asks anew.
        try await Task.sleep(for: .seconds(7))
        self.server?.terminate()
        self.server?.waitUntilExit()
        try await until("the copy") { session.selection == .mirror(chat.id) }
        XCTAssertTrue(session.changes === model)
        XCTAssertEqual(model.step, .waitingForCard("Discard waits for your answer…"))
        let late = ChangesModel(chat: chat.id, place: place, core: server.remote)
        await late.refresh()
        XCTAssertNotNil(late.unavailable)
        XCTAssertFalse(late.hasBar)

        try startServer()
        try await until("the chat again", timeout: .seconds(60)) { session.selection == .chat(chat.id, on: place) }
        XCTAssertTrue(session.changes === model && session.showsChanges)
        await waiting.value
        XCTAssertTrue(model.failed, "it restarted before the card was answered")
        XCTAssertEqual(model.notice?.contains("Aitvaras restarted there"), true, model.notice ?? "")
        XCTAssertEqual(model.message, "Half written")
        XCTAssertEqual(try String(contentsOf: folder.appendingPathComponent("notes.txt"), encoding: .utf8), "more\n")
        session.select(.newChat(project: nil))
        XCTAssertNil(session.changes, "another page closes it")
    }

    /// The offer to look at the MCP servers of a project's own `.mcp.json`,
    /// for a chat on the server (mcp-servers.md, "A project's own list").
    func testTheServersProjectOffersItsOwnList() async throws {
        let (session, server, garden) = try await gardenOnTheServer()
        let folder = URL(fileURLWithPath: try XCTUnwrap(server.folder(for: garden)))
        try Data(#"{"mcpServers": {"tracker": {"type": "http", "url": "http://127.0.0.1:9/mcp"}}}"#.utf8)
            .write(to: folder.appendingPathComponent(".mcp.json"))
        let started = await session.startChat(in: garden, on: .device(server.id), agent: .claudeCode, text: "Hello")
        XCTAssertTrue(started, session.lastError ?? "")
        let chat = try XCTUnwrap(session.openChat)
        let offered = try await chat.target.listedServers(chat: chat.id)
        XCTAssertEqual(offered, ["tracker"])
        try await chat.target.answerListedServers(chat: chat.id, review: true)
        try await until("its card") { chat.transcript.window.live.proposals.count == 1 }
        let after = try await chat.target.listedServers(chat: chat.id)
        XCTAssertEqual(after, [])
    }

    @discardableResult
    private func git(_ arguments: [String], in folder: URL) throws -> String {
        let process = Process()
        let pipe = Pipe()
        process.executableURL = URL(filePath: "/usr/bin/git")
        process.arguments = ["-C", folder.path] + arguments
        process.standardOutput = pipe
        try process.run()
        let out = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A picture an agent names in a chat on the server shows here, as the
    /// row on the screen draws it, and one that isn't there says so.
    func testPicturesOfTheServersChatsShow() async throws {
        let (session, server, garden) = try await gardenOnTheServer()
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 300, pixelsHigh: 200, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let bytes = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        let folder = URL(fileURLWithPath: try XCTUnwrap(server.folder(for: garden)))
        try bytes.write(to: folder.appendingPathComponent("chart.png"))
        let place = Place.device(server.id)
        let started = await session.startChat(
            in: garden, on: place, agent: .claudeCode, text: "![chart](chart.png)\n\n![other](other.png)")
        XCTAssertTrue(started, session.lastError ?? "")
        guard case .chat(let chat, on: place) = session.selection else { return XCTFail("\(session.selection)") }
        let open = try XCTUnwrap(session.openChat)
        // The agent echoes all it was sent; the two pictures are its end.
        func parts() -> [MarkdownPart] {
            for row in open.transcript.window.rows {
                guard case .assistant = row.item else { continue }
                let layout = TranscriptLayouts.layout(
                    row.item, actions: session.transcriptActions(open.target, chat: chat), seq: row.seq)
                return layout.parts.compactMap { if case .markdown(let part) = $0 { part } else { nil } }.suffix(2)
            }
            return []
        }
        try await until("the answer") { parts().count == 2 }
        guard case .image(let alt, let file) = parts()[0].content else { return XCTFail("\(parts()[0].content)") }
        XCTAssertNil(file.path, "nothing says where it is over there")
        XCTAssertEqual(file.pixels, CGSize(width: 300, height: 200))
        guard case .text(let note) = parts()[1].content else { return XCTFail("\(parts()[1].content)") }
        XCTAssertTrue(note.string.contains("other.png isn't in this chat's folder"), note.string)

        let view = ImageBlockView(alt: alt, file: file)
        // The machine that runs this may be on a metered connection.
        if view.waiting == .asks { view.load(asked: true) }
        try await until("the picture") { view.imageView.image != nil }
        let copy = try XCTUnwrap(file.offer.flatMap { $0.shelf.path($0) })
        XCTAssertEqual(try Data(contentsOf: URL(fileURLWithPath: copy)), bytes)
        file.offer?.show(copy)
        XCTAssertEqual(session.attachmentPreview?.path, copy)
        XCTAssertNil(session.lastError)
    }

    /// A command an agent suggests in a chat on the server runs there from
    /// this Mac (D43): the click, the keys, the output, Stop, and what the
    /// panel says when the server goes away and comes back.
    func testSuggestedCommandsRunOnTheServer() async throws {
        let (session, server, garden) = try await gardenOnTheServer()
        let place = Place.device(server.id)

        let asks = "printf 'Name? '; read name; echo \"Hello $name from $(basename \"$PWD\")\""
        let long = "sleep 300"
        let started = await session.startChat(
            in: garden, on: place, agent: .claudeCode, text: "```bash\n\(asks)\n```\n\n```bash\n\(long)\n```")
        XCTAssertTrue(started, session.lastError ?? "")
        guard case .chat(let chat, on: place) = session.selection else { return XCTFail("\(session.selection)") }
        let open = try XCTUnwrap(session.openChat)
        // The offers are those of the rows on the screen, as the buttons use them.
        func offer(_ command: String) -> RunOffer? {
            guard let row = open.transcript.window.rows.last(where: { "\($0)".contains("runs: true") }) else { return nil }
            return session.transcriptActions(open.target, chat: chat).offer?(row.seq, command)
        }
        try await until("the answer") { offer(asks) != nil }
        let run = try XCTUnwrap(offer(asks))
        XCTAssertEqual(run.commands.title(for: run.command), "Run on \(server.row.name)")
        let commands = run.commands
        func now(_ text: String) -> CommandRow? { commands.rows.last { $0.chat == chat && $0.command == text } }

        commands.press(run.command)
        try await until("it runs") { now(asks)?.running == true }
        let output = try XCTUnwrap(commands.output(of: try XCTUnwrap(now(asks)).id))
        try await until("its question") { output.text.string.contains("Name?") }
        commands.type(.text(text: "Alex"), into: try XCTUnwrap(now(asks)).id)
        commands.type(.key(key: .enter), into: try XCTUnwrap(now(asks)).id)
        try await until("its end") { now(asks)?.state == .ended(code: 0) }
        try await until("its output") { output.text.string.contains("Hello Alex from Garden") }

        // The server quits: the panel says so, and why the command is gone.
        try await Task.sleep(for: .seconds(1))
        commands.press(SuggestedCommand(chat: chat, seq: run.command.seq, command: long))
        try await until("the long one") { now(long)?.running == true }
        self.server?.terminate()
        self.server?.waitUntilExit()
        try await until("the server away") { commands.head(now(long) ?? now(asks)!).isAway }
        try startServer()
        try await until("why it ended", timeout: .seconds(60)) {
            if case .failed(_, let reason)? = commands.panels[chat] { return reason.contains("unknown how this ended") }
            return false
        }
        XCTAssertNil(session.lastError)
    }

    /// A repository without a remote, put on the server with New Project:
    /// the server gets the code from this Mac by itself, and the page says
    /// how each folder stands. With `AITVARAS_SNAPSHOT_DIR` it draws the page.
    func testANewGitProjectGetsItsCodeOnTheServer() async throws {
        let session = try await open()
        self.session = session
        await connect(session, MemoryKeyStore())
        let paired = await session.pair(link: try await pairingLink())
        XCTAssertEqual(paired, .paired, session.lastError ?? "")
        try await until("the switch") { session.devices.first?.details?.access.isEmpty == false }
        let server = try XCTUnwrap(session.devices.first)
        let place = Place.device(server.id)
        let row = try XCTUnwrap(server.details?.access.first { $0.device == session.deviceId })
        XCTAssertFalse(server.takesChats)
        XCTAssertFalse(session.needsAgent(on: place), "it doesn't let this Mac in, which is no missing agent")
        let there = try await session.core.createProject(name: "There").id
        try await session.core.setProjectStorage(projectId: there, storage: .oneDevice(device: server.id))
        try await until("its row") { session.projects.rows.first { $0.id == there }?.storage == .oneDevice(device: server.id) }
        XCTAssertFalse(session.needsFolder(there), "nor a missing folder")
        await session.setAccess(row, allowed: true, on: place)
        try await until("the server allowed") { server.takesChats }

        let repository = directory.appendingPathComponent("website")
        try FileManager.default.createDirectory(at: repository, withIntermediateDirectories: true)
        try Data("Hello\n".utf8).write(to: repository.appendingPathComponent("index.txt"))
        for arguments in [
            ["init", "-q", "-b", "main"], ["add", "-A"],
            ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-q", "-m", "First"],
        ] {
            let git = Process()
            git.executableURL = URL(fileURLWithPath: "/usr/bin/git")
            git.arguments = arguments
            git.currentDirectoryURL = repository
            try git.run()
            git.waitUntilExit()
            XCTAssertEqual(git.terminationStatus, 0)
        }

        session.startNewProject()
        let draft = try XCTUnwrap(session.projectDraft)
        draft.name = "Website"
        await draft.chooseMacFolder(repository.path)
        draft.setFolder(nil, isGit: false, on: server.id)
        XCTAssertEqual(draft.files, .git, "its folder is a repository")
        try picture(session, .new(draft), "project-new")
        await session.create(draft)
        XCTAssertNil(session.lastError)
        let id = try XCTUnwrap(session.projects.rows.first { $0.name == "Website" }).id
        func onServer() -> ProjectRow? { server.projects.rows.first { $0.id == id } }
        func onMac() -> ProjectRow? { session.projects.rows.first { $0.id == id } }

        try await until("the code on the server", timeout: .seconds(60)) {
            onServer()?.setup?.state == .ready
                && server.folder(for: id).map { FileManager.default.fileExists(atPath: $0 + "/index.txt") } == true
        }
        try await until("this Mac ready") { onMac()?.setup?.state == .ready }
        XCTAssertNil(session.lastError)
        try picture(session, .existing(try XCTUnwrap(onMac())), "project-ready")

        // A folder with other files says so and stays as it is.
        let other = directory.appendingPathComponent("home/other")
        try FileManager.default.createDirectory(at: other, withIntermediateDirectories: true)
        try Data("Mine\n".utf8).write(to: other.appendingPathComponent("mine.txt"))
        session.setFolder(other.path, for: id, on: place)
        try await until("other files") { onServer()?.setup?.state == .otherFiles }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: other.path), ["mine.txt"])
        try picture(session, .existing(try XCTUnwrap(onMac())), "project-other-files")

        // Once they are gone, looking again gets the code.
        try FileManager.default.removeItem(at: other.appendingPathComponent("mine.txt"))
        session.setUp(id, on: place)
        try await until("the code in the emptied folder", timeout: .seconds(60)) {
            FileManager.default.fileExists(atPath: other.appendingPathComponent("index.txt").path)
                && onServer()?.setup?.state == .ready
        }
        XCTAssertNil(session.lastError)
    }

    /// A project whose files are on this Mac and which is to live on the
    /// server: the server copies them when asked, and this Mac then looks
    /// through them there. With `AITVARAS_SNAPSHOT_DIR` it draws both.
    func testAProjectThatLivesOnTheServerGetsItsFilesAndShowsThem() async throws {
        let session = try await open()
        self.session = session
        await connect(session, MemoryKeyStore())
        let paired = await session.pair(link: try await pairingLink())
        XCTAssertEqual(paired, .paired, session.lastError ?? "")
        try await until("the switch") { session.devices.first?.details?.access.isEmpty == false }
        let server = try XCTUnwrap(session.devices.first)
        let place = Place.device(server.id)
        let row = try XCTUnwrap(server.details?.access.first { $0.device == session.deviceId })
        await session.setAccess(row, allowed: true, on: place)
        try await until("the server allowed") { server.takesChats }

        let notes = directory.appendingPathComponent("notes")
        try FileManager.default.createDirectory(at: notes.appendingPathComponent("docs"), withIntermediateDirectories: true)
        try Data("The plan\n".utf8).write(to: notes.appendingPathComponent("docs/Plan.md"))
        try Data("KEY=example\n".utf8).write(to: notes.appendingPathComponent(".env"))
        try Data("Read me\n".utf8).write(to: notes.appendingPathComponent("README.md"))

        session.startNewProject()
        let draft = try XCTUnwrap(session.projectDraft)
        draft.name = "Notes"
        await draft.chooseMacFolder(notes.path)
        draft.setFolder(nil, isGit: false, on: server.id)
        draft.storage = .oneDevice(device: server.id)
        await session.create(draft)
        XCTAssertNil(session.lastError)
        let id = try XCTUnwrap(session.projects.rows.first { $0.name == "Notes" }).id
        func onServer() -> ProjectRow? { server.projects.rows.first { $0.id == id } }
        func onMac() -> ProjectRow? { session.projects.rows.first { $0.id == id } }

        // Nothing is copied by itself: the row says where the files are.
        try await until("the server says where the files are") {
            onServer()?.setup?.state == .folderEmpty && onServer()?.setup?.problem.contains("files are on") == true
        }
        let folder = try XCTUnwrap(server.folder(for: id))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder), [])
        try picture(session, .existing(try XCTUnwrap(onMac())), "project-copy-offer")

        session.setUp(id, on: place)
        try await until("the files on the server", timeout: .seconds(60)) {
            onServer()?.setup?.state == .ready && FileManager.default.fileExists(atPath: folder + "/docs/Plan.md")
        }
        XCTAssertNil(session.lastError)
        XCTAssertEqual(try String(contentsOfFile: folder + "/.env", encoding: .utf8), "KEY=example\n")
        XCTAssertTrue(FileManager.default.fileExists(atPath: notes.appendingPathComponent("README.md").path), "a copy")
        try picture(session, .existing(try XCTUnwrap(onMac())), "project-copied")

        // This Mac looks through them there and opens one as a copy.
        let top = try await server.remote.listProjectFiles(projectId: id, path: "", hidden: false)
        XCTAssertEqual(top.entries.map(\.name), ["docs", "README.md"])
        let all = try await server.remote.listProjectFiles(projectId: id, path: "", hidden: true)
        XCTAssertEqual(all.entries.map(\.name), ["docs", ".env", "README.md"])
        let copy = try await server.remote.openProjectFile(projectId: id, path: "docs/Plan.md")
        XCTAssertEqual(try String(contentsOfFile: copy, encoding: .utf8), "The plan\n")
        XCTAssertFalse(copy.hasPrefix(folder), "not the file itself")
        XCTAssertFalse(FileManager.default.isWritableFile(atPath: copy))
        for outside in ["../", "../../state", "/etc/hosts"] {
            do {
                _ = try await server.remote.openProjectFile(projectId: id, path: outside)
                XCTFail("opened \(outside)")
            } catch {}
        }
        if let pictures = ProcessInfo.processInfo.environment["AITVARAS_SNAPSHOT_DIR"] {
            let request = FilesRequest(project: id, name: "Notes", device: server)
            for dark in [false, true] {
                let image = try Snapshots.render(
                    ProjectFilesSheet(session: session, request: request, listed: top) {}, width: 560, dark: dark)
                try XCTUnwrap(image.representation(using: .png, properties: [:]))
                    .write(to: URL(fileURLWithPath: pictures).appendingPathComponent("project-files-\(dark ? "dark" : "light").png"))
            }
        }
    }

    private func picture(_ session: AppSession, _ content: ProjectPage.Content, _ name: String) throws {
        guard let folder = ProcessInfo.processInfo.environment["AITVARAS_SNAPSHOT_DIR"] else { return }
        for dark in [false, true] {
            let image = try Snapshots.render(
                ProjectPage(session: session, content: content).frame(height: 1100), width: 820, dark: dark)
            try XCTUnwrap(image.representation(using: .png, properties: [:]))
                .write(to: URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(dark ? "dark" : "light").png"))
        }
    }

    /// Two Macs that never meet: the second reads the first's chats from
    /// copies the server passes on, sees a deletion take a copy away, and
    /// continues a chat here once the first Mac is gone.
    func testAnotherMacsChatsAreReadAndContinuedFromCopies() async throws {
        let first = try await open()
        session = first
        await connect(first, MemoryKeyStore())
        let firstPaired = await first.pair(link: try await pairingLink())
        XCTAssertEqual(firstPaired, .paired, first.lastError ?? "")
        let second = try await open("mac2")
        others.append(second)
        await connect(second, MemoryKeyStore(), folder: "mac2", name: "Second Mac")
        let secondPaired = await second.pair(link: try newPairingLink())
        XCTAssertEqual(secondPaired, .paired, second.lastError ?? "")
        // The server can't let it in; the first Mac can.
        try await until("the question on the first Mac") { first.devicesToLetIn.count == 1 }
        let waiting = try XCTUnwrap(first.devicesToLetIn.first)
        XCTAssertEqual(waiting.name, "Second Mac")
        await first.letIn(waiting)
        XCTAssertNil(first.lastError)
        try await until("both reach the server, and each other through it", timeout: .seconds(60)) {
            [first, second].allSatisfy { session in
                session.devices.count == 2
                    && session.devices.contains { $0.row.hasScreen == false && $0.isOnline }
                    && session.devices.contains { $0.row.hasScreen == true && $0.row.syncsThrough != nil }
            }
        }

        first.createProject(named: "Garden")
        try await until("the project on the first Mac") { first.projects.rows.count == 2 }
        let garden = try XCTUnwrap(first.projects.rows.first { $0.name == "Garden" }).id
        try await until("the project on the second Mac") {
            second.projects.rows.contains { $0.id == garden }
        }

        // Two chats on the first Mac (no agent runs in tests; the chat and
        // its first message are there all the same).
        let startedTomatoes = await first.startChat(in: garden, agent: .claudeCode, text: "Plant tomatoes")
        let startedBeans = await first.startChat(in: garden, agent: .codex, text: "Water the beans")
        XCTAssertTrue(startedTomatoes && startedBeans, first.lastError ?? "")
        try await until("both chats on the first Mac") {
            first.chats.rows.filter { $0.projectId == garden }.count == 2
        }
        let tomatoes = try XCTUnwrap(first.chats.rows.first { $0.title.contains("tomatoes") })
        let beans = try XCTUnwrap(first.chats.rows.first { $0.title.contains("beans") })
        try await until("their copies on the second Mac", timeout: .seconds(90)) {
            second.mirror(tomatoes.id) != nil && second.mirror(beans.id) != nil
        }

        // While the first Mac is online (the server reaches it), there's
        // nothing to continue here.
        let before = second.selection
        await second.continueHere(try XCTUnwrap(second.mirror(tomatoes.id)))
        XCTAssertTrue(second.lastError?.contains("online") == true, second.lastError ?? "no error")
        XCTAssertEqual(second.selection, before)
        second.lastError = nil
        // A link to a chat this Mac knows nothing of opens nothing.
        XCTAssertNil(second.open(ChatLink(chat: "00000000-0000-7000-8000-000000000000", device: nil), from: .mac))

        // In the sidebar as copies, and read-only when opened.
        let rows = second.chats(in: garden)
        XCTAssertEqual(rows.count, 2)
        XCTAssertTrue(rows.allSatisfy { $0.mirror != nil && $0.selection == .mirror($0.chat.id) })
        second.select(.mirror(tomatoes.id))
        let open = try XCTUnwrap(second.openChat)
        XCTAssertTrue(open.isMirror)
        try await until("the copy's transcript") {
            open.transcript.window.rows.contains { "\($0)".contains("Plant tomatoes") }
        }

        // The first Mac deletes one chat (after its dialog): the copy goes.
        let placed = try XCTUnwrap(first.chats(in: garden).first { $0.chat.id == beans.id })
        await first.delete(placed, stop: true)
        try await until("the copy deleted", timeout: .seconds(90)) { second.mirror(beans.id) == nil }
        XCTAssertNil(first.lastError)

        // The first Mac goes away; the second continues its chat here.
        await first.close()
        session = nil
        let copy = try XCTUnwrap(second.mirror(tomatoes.id))
        await second.continueHere(copy)
        XCTAssertNil(second.lastError)
        guard case .chat(let continued, on: .mac) = second.selection else {
            return XCTFail("the new chat isn't open: \(second.selection)")
        }
        XCTAssertNotEqual(continued, tomatoes.id)
        XCTAssertEqual(second.summary(of: continued, on: .mac)?.projectId, garden)
        XCTAssertNotNil(second.mirror(tomatoes.id), "the original's copy stays")
        // The new chat links back to the original, which opens from its copy.
        let link = try XCTUnwrap(second.summary(of: continued, on: .mac)?.continuedFrom)
        XCTAssertEqual(second.open(link, from: .mac)?.0, .mirror(tomatoes.id))
        // And the original's copy links to the new chat here (a mirror's row
        // is built on this Mac, so a link without a device means this Mac).
        try await until("the original's link") { second.mirror(tomatoes.id)?.chat.continuedAs.isEmpty == false }
        let back = try XCTUnwrap(second.mirror(tomatoes.id)?.chat.continuedAs.first)
        XCTAssertEqual(second.open(back, from: .mac)?.0, .chat(continued, on: .mac))
    }
}
