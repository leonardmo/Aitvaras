import AitvarasCore
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// The agents of a device, who may use it, its network settings and the
/// project page, against the real core.
@MainActor
final class AgentsAndProjectsTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!
    private var clis: StandInCLIs!

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-projects-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        clis = try StandInCLIs(in: directory)
        session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        try await until("the first screens") {
            session.settings.rows.hasLoaded && session.generalProjectId != nil && session.agents != nil
        }
    }

    override func tearDown() async throws {
        await session.close()
        session = nil
        clis.remove()
        try? FileManager.default.removeItem(at: directory)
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

    private func folder(_ name: String) throws -> String {
        let url = directory.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url.path
    }

    private func account(_ id: String, _ agent: ChatAgent, models: [ChatModel] = []) -> AgentAccount {
        AgentAccount(
            id: id, agent: agent, title: id, name: "", state: .signedIn, problem: nil, version: nil,
            models: models, modelsProblem: nil)
    }

    private func model(_ id: String) -> ChatModel {
        ChatModel(
            id: id, name: id, description: "", efforts: [], defaultEffort: nil, isDefault: true, more: false)
    }

    // MARK: Agents (#344, P2)

    func testAFreshInstallHasNoAgentAndAsksForOne() async throws {
        XCTAssertEqual(session.accounts(on: .mac), [])
        XCTAssertTrue(session.needsAgent(for: nil))
        session.showAddAgent(on: .mac)
        XCTAssertEqual(session.settings.location, .thisMac)
        XCTAssertEqual(session.addingAgent?.place, .mac)

        try await session.core.addAgent(agent: .codex, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        XCTAssertFalse(session.needsAgent(for: nil))
        XCTAssertEqual(session.agents(on: .mac), [.codex], "only what is set up is offered")

        let first = try XCTUnwrap(session.accounts(on: .mac)?.first)
        XCTAssertEqual(first.id, ChatAgent.codex.backend)
        session.removeAgent(first, on: .mac)
        try await until("no agent again") { session.needsAgent(for: nil) }
    }

    /// Without copies of its own, this Mac only says what is there and offers
    /// nothing.
    func testTheVersionsOfTheAgentsOnThisMac() async throws {
        try await session.core.addAgent(agent: .codex, name: "")
        try await until("its row") { session.programs(on: .mac).contains { $0.setUp } }
        let row = try XCTUnwrap(session.programs(on: .mac).first(where: \.setUp))
        XCTAssertEqual(row.agent, .codex)
        XCTAssertNil(row.update)
        XCTAssertFalse(row.offersInstall)
        XCTAssertEqual(session.programs(on: .device("gone")), [])
        await session.lookForVersions(on: .mac)
        XCTAssertNil(session.lastError, "looking is quiet")
    }

    /// The default's account is gone: Codex stays Codex, though Claude is
    /// listed first.
    func testANewChatKeepsTheAgentOfAMissingAccount() async throws {
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await session.core.addAgent(agent: .codex, name: "")
        try await until("the agents") { session.accounts(on: .mac)?.count == 2 }
        let standard = ModelChoice(agent: .codex, model: "", effort: "", account: "codex:work")
        let choice = session.newChoice(NewChatPick(), standard: standard, on: .mac)
        XCTAssertEqual(choice.agent, .codex)
        XCTAssertNil(choice.account)
    }

    /// The pick is with the draft, so leaving the new chat or losing the
    /// composer doesn't hand what was written to another agent.
    func testANewChatsPickStaysWithItsDraft() async throws {
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        let cloud = ModelChoice(agent: .claudeCode, model: "", effort: "")
        let local = ModelChoice(agent: .pi, model: "s/a", effort: "")
        session.select(.newChat(project: nil))
        XCTAssertEqual(session.newChoice(session.draft.pick, standard: cloud, on: .mac).agent, .claudeCode)
        session.draft.text = "for the local model"
        session.draft.pick.pick(local, on: .device("gone"))
        session.select(.settings)
        session.select(.newChat(project: nil))
        XCTAssertEqual(session.draft.text, "for the local model")
        XCTAssertEqual(session.newChoice(session.draft.pick, standard: cloud, on: .mac), local)
        session.settle(&session.draft.pick, on: .mac)
        XCTAssertEqual(session.newChoice(session.draft.pick, standard: cloud, on: .mac), local)
    }

    /// A check that can't tell ends with its reason, not in "Checking…", and
    /// Try Again asks the CLI again.
    func testACheckThatCantTellSaysWhyAndIsRetried() async throws {
        let added = await session.addAgent(.claudeCode, name: "", on: .mac)
        XCTAssertTrue(added)
        let claude = { self.session.accounts(on: .mac)?.first }
        try await until("the reason") { claude()?.problem != nil }
        XCTAssertEqual(claude()?.state, .unknown)

        try clis.answer("claude", #"echo '{"loggedIn":true,"authMethod":"claude.ai"}'"#)
        session.checkSignIns(on: .mac)
        try await until("the state") { claude()?.state == .signedIn }
        XCTAssertNil(claude()?.problem)
    }

    func testASecondAccountNeedsANameAndCanBeRenamed() async throws {
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the first") { session.accounts(on: .mac)?.count == 1 }
        do {
            try await session.core.addAgent(agent: .claudeCode, name: " ")
            XCTFail("two accounts without a name can't be told apart")
        } catch {}
        try await session.core.addAgent(agent: .claudeCode, name: "Work")
        try await until("the second") { session.accounts(on: .mac)?.count == 2 }
        let work = try XCTUnwrap(session.accounts(on: .mac)?.first { $0.name == "Work" })
        XCTAssertEqual(work.title, "Claude Code (Work)")
        session.renameAgent(work, to: "Office", on: .mac)
        try await until("its new name") {
            session.accounts(on: .mac)?.contains { $0.id == work.id && $0.name == "Office" } == true
        }

        // Agents are off here, as in any isolated profile: removing the
        // first account leaves the machine's own login alone.
        try await session.core.removeAgent(account: ChatAgent.claudeCode.backend)
        XCTAssertFalse(clis.log.contains("logout"), clis.log)
        do {
            try await session.core.removeAgent(account: work.id)
            XCTFail("the stand-in's sign-out fails, and the user has to know")
        } catch {
            let message = AppSession.describe(error)
            XCTAssertTrue(message.contains("is removed, but couldn't be signed out"), message)
        }
        try await until("its removal all the same") { session.accounts(on: .mac)?.isEmpty == true }
        XCTAssertTrue(clis.log.contains("claude auth logout"), "its own accounts do sign out")
    }

    func testThePickerListsEachAccountWithItsOwnModels() {
        let options = AgentOption.all(
            [.claudeCode, .codex],
            accounts: [account("claude", .claudeCode), account("claude@work", .claudeCode, models: [model("big")])],
            models: [.claudeCode: [model("small")]])
        XCTAssertEqual(options.map(\.id), ["claude", "claude@work", "codex"])
        XCTAssertEqual(options.map(\.account), [nil, "claude@work", nil])
        XCTAssertEqual(options[0].models, [], "its own list isn't read yet, and another one's would be refused")
        XCTAssertEqual(options[1].models.map(\.id), ["big"])

        // Another account's pick doesn't carry over.
        let work = ModelChoice(agent: .claudeCode, model: "big", effort: "", account: "claude@work")
        let first = ModelChoice.forNewChat(
            agent: .claudeCode, picked: work, projectDefault: nil, here: true, in: [model("small")])
        XCTAssertEqual(first, ModelChoice(agent: .claudeCode, model: "small", effort: ""))
        let kept = ModelChoice.forNewChat(
            agent: .claudeCode, account: "claude@work", picked: work, projectDefault: nil, here: true,
            in: [model("big")])
        XCTAssertEqual(kept, work)
    }

    // MARK: Network (D9)

    func testReachableOnAndPortTakeOnlyWhatTheyCan() {
        XCTAssertEqual(NetworkGroup.json(["192.0.2.1"], "192.0.2.2", on: true), #"["192.0.2.1","192.0.2.2"]"#)
        XCTAssertNil(NetworkGroup.json(["192.0.2.1"], "192.0.2.1", on: false), "none left: all networks")
        XCTAssertEqual(NetworkGroup.port(" 51820 "), 51820)
        for bad in ["", "0", "80", "70000", "-1", "port"] { XCTAssertNil(NetworkGroup.port(bad), bad) }
    }

    // MARK: The project page (J1, R1)

    func testANewProjectNeedsANameAndAFolder() {
        let draft = ProjectDraft()
        XCTAssertEqual(draft.missing, "Give it a name first.")
        draft.name = "  "
        XCTAssertNotNil(draft.missing)
        draft.name = "Garden"
        XCTAssertNil(draft.missing)
        draft.macFolder = .none
        XCTAssertEqual(draft.missing, "It needs a folder on at least one device.")
        draft.deviceFolders["server"] = .some(nil)
        XCTAssertNil(draft.missing, "one on another device is enough")
    }

    func testARepositoryPreselectsGitUntilTheUserPicks() async throws {
        let draft = ProjectDraft()
        XCTAssertEqual(draft.files, .linkedFolder)
        let path = try folder("repo")
        await draft.chooseMacFolder(path)
        XCTAssertEqual(draft.files, .linkedFolder)
        try FileManager.default.createDirectory(atPath: path + "/.git", withIntermediateDirectories: true)
        await draft.chooseMacFolder(path)
        XCTAssertEqual(draft.files, .git)
        draft.macFolder = .standard
        draft.setFolder("/srv/repo", isGit: true, on: "server")
        XCTAssertEqual(draft.files, .git)
        draft.setFolder(nil, isGit: false, on: "server")
        XCTAssertEqual(draft.files, .linkedFolder)

        // Nothing can be only on a device that is left out.
        draft.storage = .oneDevice(device: "server")
        draft.runsOn = .device(device: "server")
        draft.leaveOut("server")
        XCTAssertEqual(draft.files, .linkedFolder)
        XCTAssertEqual(draft.runsOn, .thisDevice)
        draft.storage = .linkedFolder
        draft.setFolder("/srv/repo", isGit: true, on: "server")
        XCTAssertEqual(draft.files, .linkedFolder, "what the user picked stays")
    }

    func testAFolderSaysHowItStandsAndWhatHelps() {
        let empty = ProjectSetup(state: .folderEmpty, problem: "The code isn't here.")
        XCTAssertEqual(empty.line(git: true), "Folder empty. The code isn't here.")
        XCTAssertEqual(empty.state.again(git: true), "Get the Code")
        XCTAssertEqual(empty.state.again(git: false), "Check Again")
        XCTAssertEqual(ProjectSetup(state: .downloading, problem: "").line(git: true), "Downloading")
        XCTAssertEqual(ProjectSetup(state: .ready, problem: "").line(git: true), "Ready")
        XCTAssertNil(ProjectSetup(state: .ready, problem: "").line(git: false))
        for state in [SetupState.needsSignIn, .waitingForDevice, .failed] {
            XCTAssertEqual(state.again(git: true), "Try Again")
        }
        for state in [SetupState.ready, .downloading, .otherFiles, .insideRepository] {
            XCTAssertNil(state.again(git: true))
        }
    }

    func testTheOneDeviceAProjectLivesOnOffersToCopyItsFiles() {
        XCTAssertEqual(SetupState.folderEmpty.again(git: false, copies: true), "Copy Files")
        XCTAssertEqual(SetupState.waitingForDevice.again(git: false, copies: true), "Try Again")
        XCTAssertNil(SetupState.downloading.again(git: false, copies: true))
    }

    func testANewProjectIsCreatedOnADeviceThatCanBeReachedAndLosesAnUnpairedOne() {
        let draft = ProjectDraft()
        draft.setFolder(nil, isGit: false, on: "server")
        draft.setFolder("/srv/repo", isGit: true, on: "box")
        draft.storage = .oneDevice(device: "box")
        XCTAssertEqual(draft.firstDevice(among: ["server", "box"], reachable: ["server", "box"]), "server")
        XCTAssertEqual(draft.firstDevice(among: ["server", "box"], reachable: ["box"]), "box")
        XCTAssertEqual(draft.firstDevice(among: ["server", "box"], reachable: []), "server")
        draft.mirrors = .selected(devices: ["this-mac", "box"])
        draft.keepOnly(paired: ["server"], thisMac: "this-mac")
        XCTAssertEqual(draft.mirrors, .selected(devices: ["this-mac"]), "this Mac is no paired device, but stays")
        draft.mirrors = .selected(devices: ["box"])
        draft.keepOnly(paired: ["server"], thisMac: "this-mac")
        XCTAssertEqual(draft.mirrors, .off, "not on all devices")
        XCTAssertEqual(Array(draft.deviceFolders.keys), ["server"])
        XCTAssertEqual(draft.files, .linkedFolder, "nothing can be only on a device that is gone")
    }

    func testTheWayUpInAProjectsFilesEndsAtItsFolder() {
        XCTAssertNil(projectFolderAbove(""))
        XCTAssertEqual(projectFolderAbove("docs"), "")
        XCTAssertEqual(projectFolderAbove("docs/plans"), "docs")
        XCTAssertEqual(ProjectFile(name: "docs", path: "docs", isFolder: true, bytes: 0, modifiedMs: 0).detail, "")
    }

    func testCreateProjectSetsEverythingAndOpensAChat() async throws {
        session.startNewProject()
        XCTAssertEqual(session.selection, .newProject)
        let draft = try XCTUnwrap(session.projectDraft)
        let path = try folder("garden")
        draft.name = " Garden "
        draft.instructions = "Use metric units."
        draft.macFolder = .existing(path)
        draft.agent = ModelChoice(agent: .codex, model: "", effort: "")
        draft.mode = .ask
        draft.storage = .git
        draft.mirrors = .off

        // Looking elsewhere keeps what was typed.
        session.select(.activity)
        session.startNewProject()
        XCTAssertTrue(session.projectDraft === draft)

        await session.create(draft)
        XCTAssertNil(session.lastError)
        XCTAssertNil(session.projectDraft)
        let project = try XCTUnwrap(session.projects.rows.first { $0.name == "Garden" })
        XCTAssertEqual(session.selection, .newChat(project: project.id))
        XCTAssertEqual(project.folder, path)
        XCTAssertEqual(project.instructions, "Use metric units.")
        try await until("its files") {
            let row = session.projects.rows.first { $0.id == project.id }
            return row?.storage == .git && row?.mirrors == .off
        }

        // The same values on its settings page.
        let own = ProjectSettings(project: project.id, core: session.core)
        try await until("its settings") { own.agent != nil && own.mode != nil }
        XCTAssertEqual(own.agent?.agent, .codex)
        XCTAssertEqual(own.mode, .ask)
        own.close()
    }

    func testAProjectsSetupCommandAndBuildCaches() async throws {
        let id = try await session.core.createProject(name: "Garden").id
        let own = ProjectSettings(project: id, core: session.core)
        try await until("its row") { own.setup != nil }
        XCTAssertEqual(own.setup?.valueJson, "\"\"", "shown while there is none")
        guard case .text(let length)? = own.setup?.control else { return XCTFail("a line of text") }
        XCTAssertEqual(length, 1000)
        session.settings.set(SettingIds.projectSetup, SettingJSON.quoted("npm ci && make"), project: id)
        try await until("the command") { own.setup.flatMap { SettingJSON.string($0.valueJson) } == "npm ci && make" }
        own.close()

        let bytes = try await session.core.projectCacheSize(projectId: id)
        XCTAssertEqual(bytes, 0)
        await session.clearCaches(of: id, on: .mac)
        XCTAssertNil(session.lastError, "nothing to clear is fine")
    }

    func testACreatedProjectLeavesTheUserWhereTheyWent() async throws {
        session.startNewProject()
        let draft = try XCTUnwrap(session.projectDraft)
        draft.name = "Garden"
        draft.macFolder = .existing(try folder("garden"))
        let creating = Task { await session.create(draft) }
        while !draft.creating { await Task.yield() }
        session.select(.settings)
        await creating.value
        XCTAssertTrue(session.projects.rows.contains { $0.name == "Garden" })
        XCTAssertEqual(session.selection, .settings)
        XCTAssertNil(session.projectDraft)
    }

    func testAProjectBegunDuringCreationIsKept() async throws {
        session.startNewProject()
        let first = try XCTUnwrap(session.projectDraft)
        first.name = "Garden"
        first.macFolder = .existing(try folder("garden"))
        let creating = Task { await session.create(first) }
        while !first.creating { await Task.yield() }
        session.cancelNewProject()
        session.startNewProject()
        let second = try XCTUnwrap(session.projectDraft)
        second.name = "Kitchen"
        await creating.value
        XCTAssertTrue(session.projectDraft === second)
        XCTAssertEqual(session.selection, .newProject)
    }

    func testAFolderThatIsGoneCreatesNothingAndKeepsTheForm() async throws {
        session.startNewProject()
        let draft = try XCTUnwrap(session.projectDraft)
        draft.name = "Garden"
        draft.macFolder = .existing(directory.appendingPathComponent("missing").path)
        await session.create(draft)
        XCTAssertNotNil(session.lastError)
        XCTAssertTrue(session.projectDraft === draft)
        XCTAssertEqual(session.selection, .newProject)
        XCTAssertFalse(draft.creating)
        XCTAssertFalse(session.projects.rows.contains { $0.name == "Garden" })
        session.cancelNewProject()
        XCTAssertNil(session.projectDraft)
        XCTAssertEqual(session.selection, .newChat(project: nil))
    }

    func testAProjectWithoutAFolderAsksForOne() async throws {
        let id = try await session.core.createProject(name: "Garden").id
        try await until("the project") { session.projects.rows.count == 2 }
        XCTAssertTrue(session.needsFolder(id))
        XCTAssertFalse(session.needsFolder(try XCTUnwrap(session.generalProjectId)), "General has its own")
        session.setFolder(try folder("garden"), for: id, on: .mac)
        try await until("the folder") { !session.needsFolder(id) }
        XCTAssertEqual(session.placesWithoutFolder(for: id), [])
    }

    func testLinkedProjectsShowAndGo() async throws {
        let garden = try await session.core.createProject(name: "Garden").id
        let kitchen = try await session.core.createProject(name: "Kitchen").id
        session.link(garden, reads: kitchen, linked: true)
        func links(_ id: String) -> [String] {
            session.projects.rows.first { $0.id == id }?.links.map(\.name) ?? []
        }
        try await until("the link") { links(garden) == ["Kitchen"] }
        XCTAssertEqual(links(kitchen), [], "in one direction only")
        session.link(garden, reads: kitchen, linked: false)
        try await until("no link") { links(garden).isEmpty }
    }

    func testSettingsLeadBackToTheProjectPage() async throws {
        let id = try await session.core.createProject(name: "Garden").id
        try await until("the project") { session.projects.rows.count == 2 }
        session.select(.project(id))
        session.select(.settings)
        session.leaveSettings()
        XCTAssertEqual(session.selection, .project(id))
    }

    /// Every new page draws, in the states the tests above reach.
    func testThePagesDraw() async throws {
        let id = try await session.core.createProject(name: "Garden").id
        try await until("the project") { session.projects.rows.count == 2 }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1000, height: 700), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: RootView(session: session))
        window.contentView = host
        session.settings.location = .thisMac
        for selection in [SidebarSelection.newChat(project: id), .project(id), .settings] {
            session.select(selection)
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(50))
            XCTAssertEqual(session.selection, selection)
        }
        session.startNewProject()
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertNil(session.lastError)
        window.contentView = nil
    }

    /// This Mac's page loads the search service by itself. Its group is empty
    /// until then, so it can't be what starts the loading.
    func testThisMacsPageLoadsTheSearchService() async throws {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1000, height: 700), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: ThisMacPage(session: session))
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        try await until("the search service") { session.webSearch(on: .mac) != nil }
        XCTAssertNil(session.webSearch(on: .mac)?.service)
        window.contentView = nil
    }
}
