import AitvarasCore
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// Settings (#232) against the real core: values come from the registry,
/// changes go through the core and come back, search jumps to a page, and
/// the look of this Mac is the core's.
@MainActor
final class SettingsTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!
    private var savedMode: Appearance.Mode = .system
    private var savedBackdrop: Appearance.Backdrop = .dusk
    private var savedColors: [String] = []

    override func setUp() async throws {
        _ = NSApplication.shared
        savedMode = Appearance.shared.mode
        savedBackdrop = Appearance.shared.backdrop
        savedColors = Appearance.shared.customColors
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-settings-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        try await until("settings load") { session.settings.rows.hasLoaded }
    }

    override func tearDown() async throws {
        Appearance.shared.onChange = nil
        Appearance.shared.applyingFromCore {
            Appearance.shared.mode = savedMode
            Appearance.shared.backdrop = savedBackdrop
            Appearance.shared.customColors = savedColors
        }
        await session.close()
        session = nil
        try? FileManager.default.removeItem(at: directory)
    }

    private func until(
        _ what: String, timeout: Duration = .seconds(20), _ condition: () -> Bool
    ) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    /// #543: Allow Command adds the exact command of a project's folder, or
    /// says why not; Remove takes it away.
    func testACommandIsAllowedAndRemoved() async throws {
        let folder = directory.appending(path: "site")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let project = try await session.core.createProject(name: "Site")
        do {
            try await session.settings.allowCommand("npm test", in: project.id)
            XCTFail("a project without a folder took a command")
        } catch {}
        try await session.core.setProjectFolder(projectId: project.id, folder: folder.path)
        do {
            try await session.settings.allowCommand("npm test && id", in: project.id)
            XCTFail("a compound command was added")
        } catch {}
        try await session.settings.allowCommand("npm  test", in: project.id)
        try await until("the entry") { session.settings.grants.rows.count == 1 }
        let entry = try XCTUnwrap(session.settings.grants.rows.first)
        XCTAssertEqual(entry.tool, "npm test")
        XCTAssertTrue(try XCTUnwrap(entry.hint).hasSuffix("/site"))
        session.settings.removeGrant(entry)
        try await until("no entry") { session.settings.grants.rows.isEmpty }
    }

    func testAChangeGoesThroughTheCoreAndComesBack() async throws {
        let settings = session.settings
        XCTAssertEqual(settings.row("chats.mode")?.valueJson, "\"auto\"")
        XCTAssertEqual(settings.rows(on: .chats).map(\.id), [
            "chats.agent", "chats.model", "chats.effort", "chats.mode", "chats.generalHistory",
            "chats.webAccess", "chats.fullAccessMinutes", "chats.explain.claude", "chats.explain.codex",
            "chats.explain.pi",
        ])
        XCTAssertEqual(settings.row("chats.generalHistory")?.valueJson, "false")
        settings.set("chats.generalHistory", "true")
        try await until("General history enabled") { settings.row("chats.generalHistory")?.valueJson == "true" }
        settings.set("chats.generalHistory", nil)
        try await until("General history off again") { settings.row("chats.generalHistory")?.valueJson == "false" }
        settings.set("chats.mode", SettingJSON.quoted("ask"))
        try await until("the new mode") { settings.row("chats.mode")?.valueJson == "\"ask\"" }
        XCTAssertEqual(settings.row("chats.mode")?.isDefault, false)
        settings.set("chats.mode", nil)
        try await until("the default again") { settings.row("chats.mode")?.isDefault == true }

        // A value the core refuses changes nothing and says why.
        settings.set("chats.mode", SettingJSON.quoted("turbo"))
        try await until("the refusal") { session.lastError != nil }
        XCTAssertEqual(settings.row("chats.mode")?.valueJson, "\"auto\"")
    }

    func testExplanationsAreOnForCloudAgentsAndOffForLocalModels() async throws {
        let settings = session.settings
        XCTAssertTrue(session.explains(.claudeCode))
        XCTAssertTrue(session.explains(.codex))
        XCTAssertFalse(session.explains(.pi))
        XCTAssertFalse(session.explains(nil))
        settings.set("chats.explain.claude", SettingJSON.quoted("off"))
        try await until("off") { !session.explains(.claudeCode) }
        XCTAssertTrue(session.explains(.codex))
    }

    func testTheExplainMenuHoldsOffOnAndTheModels() {
        let models = [(id: "tiny-1", name: "Tiny")]
        XCTAssertEqual(
            ExplainChoices.options(agent: "claude", value: "default", models: models).map(\.name),
            ["Off", "Small model", "Tiny"])
        XCTAssertEqual(
            ExplainChoices.options(agent: "pi", value: "off", models: []).map(\.name), ["Off", "The chat's own model"])
        // Picked on another device, whose list this one doesn't have.
        XCTAssertEqual(
            ExplainChoices.options(agent: "codex", value: "other-2", models: models).map(\.id),
            ["off", "default", "tiny-1", "other-2"])
    }

    func testSearchOpensTheSettingsPage() {
        let settings = session.settings
        let hit = try? XCTUnwrap(settings.search("full access").first { $0.settingId == "chats.mode" })
        XCTAssertNotNil(hit)
        if let hit { XCTAssertEqual(settings.open(hit), .chats) }
        XCTAssertEqual(settings.location, .chats)
        XCTAssertEqual(settings.highlighted, "chats.mode")

        let pair = settings.search("pair").first { $0.page == .addDevice }
        XCTAssertNotNil(pair)
        if let pair { XCTAssertEqual(settings.open(pair), .addDevice) }

        // The project page isn't in Settings: found, but opened there.
        let project = settings.search("full access").first { $0.page == .project }
        XCTAssertNotNil(project)
        if let project { XCTAssertNil(settings.open(project)) }
    }

    /// General has no builds: the setup command is on a project with a repository.
    func testSearchOpensTheProjectThatHasTheSetting() async throws {
        let mode = try XCTUnwrap(session.settings.search("full access").first { $0.page == .project })
        let setup = try XCTUnwrap(session.settings.search("setup command").first { $0.page == .project })
        XCTAssertEqual(session.project(for: mode)?.id, session.generalProjectId)
        XCTAssertNil(session.project(for: setup))
        let garden = try await session.core.createProject(name: "Garden").id
        try await session.core.setProjectStorage(projectId: garden, storage: .git)
        let session = try XCTUnwrap(session)
        for _ in 0..<100 where session.project(for: setup) == nil { try await Task.sleep(for: .milliseconds(50)) }
        XCTAssertEqual(session.project(for: setup)?.id, garden)
        XCTAssertEqual(session.place(of: setup), "Garden › Builds")
        XCTAssertEqual(session.place(of: mode), mode.place)
    }

    func testThisMacsLookIsTheCores() async throws {
        let settings = session.settings
        Appearance.shared.mode = .dark
        try await until("the core has it") {
            settings.row(SettingIds.appearanceMode)?.valueJson == "\"dark\""
        }
        settings.set(SettingIds.appearanceMode, SettingJSON.quoted("light"))
        try await until("the window follows") { Appearance.shared.mode == .light }
    }

    func testTheChatTextSizeIsTheCores() async throws {
        let settings = session.settings
        defer { Appearance.shared.resetChatTextSize() }
        Appearance.shared.makeChatTextBigger()
        try await until("the core has it") {
            settings.row(SettingIds.chatTextSize)?.valueJson == "\"14\""
        }
        settings.set(SettingIds.chatTextSize, SettingJSON.quoted("18"))
        try await until("the chat follows") { Appearance.shared.chatSize == 18 }
        // A size this version doesn't offer is refused by the core.
        settings.set(SettingIds.chatTextSize, SettingJSON.quoted("40"))
        try await until("the refusal") { session.lastError != nil }
        XCTAssertEqual(Appearance.shared.chatSize, 18)
    }

    /// The look this Mac had before it moved into the core is carried over
    /// once, not overwritten by the core's defaults first.
    func testTheLookFromBeforeIsCarriedOver() async throws {
        let suite = "aitvaras-settings-carry-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set("dark", forKey: "appearance.mode")
        defaults.set("moss", forKey: "appearance.backdrop")
        defaults.set(true, forKey: Motion.alwaysAnimateKey)
        let savedMotion = Motion.defaults
        Motion.defaults = defaults
        defer { Motion.defaults = savedMotion }
        let appearance = Appearance(defaults: defaults, setAppearance: { _ in })
        let model = SettingsModel(core: session.core, defaults: defaults, appearance: appearance)
        try await until("the old look in the core") {
            model.row(SettingIds.appearanceMode)?.valueJson == "\"dark\""
                && model.row(SettingIds.backdrop)?.valueJson == "\"moss\""
                && model.row(SettingIds.alwaysAnimate)?.valueJson == "true"
        }
        XCTAssertEqual(appearance.mode, .dark)
        XCTAssertEqual(appearance.backdrop, .moss)
        XCTAssertTrue(Motion.alwaysAnimate)
    }

    /// Only this Mac's own page passes on what macOS allows; the row goes to
    /// the group of the setting it belongs to.
    func testARefusalStandsWithTheNotificationSettings() throws {
        let rows = session.settings.rows(on: .device)
        let group = try XCTUnwrap(rows.first { $0.id == SettingIds.notifications }).group
        let mine = RegistryGroups(model: session.settings, rows: rows, notifications: .refused)
        XCTAssertEqual(mine.notice(in: group)?.label, "macOS doesn't allow notifications")
        for other in Set(rows.map(\.group)) where other != group { XCTAssertNil(mine.notice(in: other)) }
        XCTAssertNil(RegistryGroups(model: session.settings, rows: rows).notice(in: group), "another device's page")
    }

    /// A chat shows the sign-in card whenever its project's server lacks one
    /// here: it ended, or this Mac never had it. Not Now and Sign Out end it.
    func testAChatAsksForAMissingSignIn() async throws {
        let project = try await session.core.createProject(name: "Garden").id
        let server = try await session.core.addMcpServer(input: McpServerInput(
            name: "tracker", kind: .http, target: "https://mcp.example.com/mcp", args: [], settings: [],
            runsLocallyOnly: false, allProjects: true))
        let settings = session.settings
        try await until("the server") { settings.mcpServers.rows.contains { $0.id == server } }
        func state(_ status: McpSignInStatus) {
            settings.show([McpSignIn(serverId: server, status: status, host: nil, url: nil, problem: nil)])
        }
        func asked() -> Bool { !settings.endedSignIns(in: project).isEmpty }
        XCTAssertFalse(asked())
        for missing in [McpSignInStatus.needed, .again] {
            state(missing)
            XCTAssertTrue(asked(), "\(missing)")
            XCTAssertTrue(settings.endedSignIns(in: "another project").isEmpty)
            state(.signedIn)
            XCTAssertFalse(asked())
        }
        // It has no sign-in, and then its key works.
        state(.needed)
        state(.failed)
        settings.show([])
        XCTAssertFalse(asked())
        state(.needed)
        settings.putOffSignIn(server)
        XCTAssertFalse(asked())
        state(.signedIn)
        settings.signOut(server)
        state(.needed)
        XCTAssertFalse(asked(), "the user signed out themself")
    }

    /// A server's page (mcp-servers.md, "One server") over the real core.
    func testAServersPageChangesIt() async throws {
        let settings = session.settings
        let id = try await session.core.addMcpServer(input: McpServerInput(
            name: "tracker", kind: .http, target: "https://127.0.0.1:9/mcp", args: [],
            settings: [McpSettingInput(name: "X-Key", value: nil)], runsLocallyOnly: false, allProjects: true))
        func row() -> McpServerRow? { settings.mcpServers.rows.first }
        try await until("the server") { row() != nil }
        let server = try XCTUnwrap(row())
        XCTAssertTrue(settings.tools(of: server).isEmpty)

        settings.mark(McpToolRow(tool: "close", mark: .change, changed: false, definition: "1"), as: .critical, of: server)
        try await until("the mark") { row()?.marks.first?.mark == .critical }
        // What the server lists now, with the mark for the version it is for.
        let listed = [("close", "1"), ("find", "1")].map {
            McpToolRow(tool: $0.0, mark: .change, changed: false, definition: $0.1)
        }
        settings.show(connected: listed, to: id)
        XCTAssertEqual(settings.tools(of: try XCTUnwrap(row())).map(\.mark), [.critical, .change])
        settings.show(connected: [McpToolRow(tool: "close", mark: .change, changed: true, definition: "2")], to: id)
        XCTAssertEqual(settings.tools(of: try XCTUnwrap(row())).map(\.changed), [true])

        let same = try await settings.changeAddress(of: server, to: "https://127.0.0.1:9/v2")
        XCTAssertEqual(same, id)
        do {
            _ = try await settings.changeAddress(of: server, to: "http://127.0.0.1:9/v2")
            XCTFail("a key needs HTTPS")
        } catch { XCTAssertTrue(AppSession.describe(error).contains("HTTPS")) }
        let other = try await settings.changeAddress(of: server, to: "https://127.0.0.2:9/mcp")
        XCTAssertNotEqual(other, id)
        try await until("the new server") { row()?.id == other }
        XCTAssertEqual(row()?.secretSettings, ["X-Key"])
        do {
            try await settings.replaceSecret("X-Other", of: try XCTUnwrap(row()), with: "example-key")
            XCTFail("it has no such secret")
        } catch {}
        do {
            try await settings.replaceSecret("X-Key", of: try XCTUnwrap(row()), with: "example-key", on: "gone")
            XCTFail("the chosen device isn't there, and this Mac must not take its place")
        } catch { XCTAssertEqual(AppSession.describe(error), ServerWords.gone) }
        XCTAssertFalse(settings.takesFirstKey(try XCTUnwrap(row())), "it has one")
    }

    /// Add Key… on a server's page (mcp-servers.md, "The first key").
    func testAServersFirstKey() async throws {
        let settings = session.settings
        func add(_ name: String, _ kind: McpServerKind, _ target: String) async throws -> McpServerRow {
            let id = try await session.core.addMcpServer(input: McpServerInput(
                name: name, kind: kind, target: target, args: [], settings: [],
                runsLocallyOnly: false, allProjects: true))
            try await until(name) { settings.mcpServers.rows.contains { $0.id == id } }
            return try XCTUnwrap(settings.mcpServers.rows.first { $0.id == id })
        }
        let command = try await add("command", .stdio, "/usr/bin/true")
        XCTAssertFalse(settings.takesFirstKey(command))
        let plain = try await add("plain", .http, "http://127.0.0.1:9/mcp")
        XCTAssertFalse(settings.takesFirstKey(plain), "no key without encryption")
        let server = try await add("tracker", .http, "https://127.0.0.1:9/mcp")
        XCTAssertTrue(settings.takesFirstKey(server))
        for status: McpSignInStatus in [.needed, .again, .waiting, .signedIn] {
            settings.show([McpSignIn(serverId: server.id, status: status, host: nil, url: nil, problem: nil)])
            XCTAssertFalse(settings.takesFirstKey(server), "it has a sign-in")
        }
        settings.show([])
        do {
            try await settings.replaceSecret(nil, of: server, with: "example-key", on: "gone")
            XCTFail("the chosen device isn't there, and this Mac must not take its place")
        } catch { XCTAssertEqual(AppSession.describe(error), ServerWords.gone) }
        XCTAssertEqual(settings.mcpServers.rows.first { $0.id == server.id }?.secretSettings, [])
        // Its store for keys opens with the device's own key.
        await session.connectDevices(
            keys: MemoryKeyStore(), peersFile: directory.appendingPathComponent("peers.json"),
            name: "Test Mac", version: "0.0.0")
        try await settings.replaceSecret(nil, of: server, with: "example-key")
        try await until("the key's name") {
            settings.mcpServers.rows.first { $0.id == server.id }?.secretSettings == ["Authorization"]
        }
    }

    /// A corrected address or key is tried at once, and an attempt with the
    /// old one that ends later says nothing any more.
    func testOnlyTheLatestAttemptCounts() async throws {
        let settings = session.settings
        let (gate, open) = AsyncStream<Void>.makeStream()
        settings.attempt("s") {
            for await _ in gate { break }
            return .failed(problem: "old", hasKey: false)
        }
        settings.attempt("s") { .failed(problem: "a second click", hasKey: false) }
        XCTAssertNil(settings.connections["s"])
        settings.attempt("s", again: true) { .failed(problem: "new", hasKey: true) }
        try await until("the new attempt") { settings.connections["s"] == .failed(problem: "new", hasKey: true) }
        XCTAssertFalse(settings.connecting.contains("s"))
        open.yield()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(settings.connections["s"], .failed(problem: "new", hasKey: true))
    }

    func testOnlyAnotherHostPortOrSchemeMovesAServer() {
        let old = "https://mcp.example.com/mcp"
        for same in [old, "https://mcp.example.com/v2", "https://MCP.example.com", "", "https://", "x"] {
            XCTAssertFalse(ServerWords.moves(from: old, to: same), same)
        }
        for other in ["https://mcp.example.net/mcp", "https://mcp.example.com:8443/mcp", "http://mcp.example.com/mcp"] {
            XCTAssertTrue(ServerWords.moves(from: old, to: other), other)
        }
    }

    /// Dragging across the color picker sends the last color only: it wins,
    /// and the activity log has one entry, not one per step.
    func testQuickChangesSendTheLastOne() async throws {
        let settings = session.settings
        for step in 0..<50 {
            Appearance.shared.customColors = [String(format: "%06X", step), "000000"]
        }
        Appearance.shared.customColors = ["ABCDEF", "123456"]
        try await until("the last colors") {
            settings.row(SettingIds.backdropColors)?.valueJson == "[\"ABCDEF\",\"123456\"]"
        }
        let log = try await session.core.searchActivity(query: "colors", limit: 100)
        XCTAssertEqual(log.hits.count, 1, "\(log.hits.map(\.summary))")
    }

    /// A color still waiting to be sent goes to the core when the session
    /// closes, and a change of mode doesn't wait at all.
    func testNothingWaitingIsLostOnClose() async throws {
        let settings = session.settings
        Appearance.shared.mode = .dark
        try await until("the mode at once") {
            settings.row(SettingIds.appearanceMode)?.valueJson == "\"dark\""
        }
        Appearance.shared.customColors = ["0A0B0C", "0D0E0F"]
        await settings.flush()
        try await until("the waiting colors") {
            settings.row(SettingIds.backdropColors)?.valueJson == "[\"0A0B0C\",\"0D0E0F\"]"
        }
    }

    /// Back leads to what was open before, also after going from page to
    /// page, and never to a chat that is gone.
    func testBackFromSettingsReturnsToWhatWasOpen() {
        session.select(.memory)
        session.select(.settings)
        session.select(.devices)
        session.leaveSettings()
        XCTAssertEqual(session.selection, .memory)

        session.select(.chat("gone"))
        session.select(.settings)
        session.leaveSettings()
        XCTAssertEqual(session.selection, .newChat(project: nil))
    }

    /// Memory, Activity and Settings are toggles: the open one, pressed
    /// again, leads back to the chats.
    func testPressingAnOpenPageAgainLeadsBackToTheChats() {
        session.select(.newChat(project: "p"))
        for page: SidebarSelection in [.memory, .activity, .settings] {
            session.toggle(page)
            XCTAssertEqual(session.selection, page)
            session.toggle(page)
            XCTAssertEqual(session.selection, .newChat(project: "p"), "\(page)")
        }
        // From page to page, then back: still the chat, not the page before.
        session.toggle(.memory)
        session.toggle(.settings)
        session.select(.devices)
        session.toggle(.settings)
        XCTAssertEqual(session.selection, .newChat(project: "p"))
        // A chat that is gone gives a new chat.
        session.select(.chat("gone"))
        session.toggle(.activity)
        session.toggle(.activity)
        XCTAssertEqual(session.selection, .newChat(project: nil))
    }

    /// The buttons to the other pages stay where they are when Settings
    /// takes the chats' place, and Settings' own leads back from there.
    func testTheBottomButtonsStayInSettings() throws {
        let appearance = Appearance(defaults: UserDefaults(suiteName: "bottom-row") ?? .standard) { _ in }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 260, height: 600), styleMask: [.titled],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: SidebarView(session: session, appearance: appearance))
        window.contentView = host
        /// The last line of the sidebar, as drawn.
        func bottom() throws -> Data {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.4))
            let line = NSRect(x: 0, y: host.isFlipped ? 600 - 44 : 0, width: 170, height: 40)
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: line))
            host.cacheDisplay(in: line, to: bitmap)
            return try XCTUnwrap(bitmap.tiffRepresentation)
        }
        session.select(.newChat(project: nil))
        let chats = try bottom()
        session.toggle(.settings)
        XCTAssertEqual(try bottom(), chats)
        // They differ where a button is on, so the picture isn't empty.
        session.toggle(.memory)
        XCTAssertNotEqual(try bottom(), chats)
        session.toggle(.settings)
        session.toggle(.settings)
        XCTAssertEqual(session.selection, .newChat(project: nil))
        XCTAssertEqual(try bottom(), chats)
    }

    func testEveryPageRenders() {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1000, height: 700),
            styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: SettingsPane(session: session))
        window.contentView = host
        for location: SettingsLocation in [.chats, .mcpServers, .permissions, .thisMac, .appearance, .addDevice, .device("gone")] {
            session.settings.location = location
            host.layoutSubtreeIfNeeded()
            XCTAssertGreaterThan(host.fittingSize.height, 0, "\(location)")
        }
    }
}
