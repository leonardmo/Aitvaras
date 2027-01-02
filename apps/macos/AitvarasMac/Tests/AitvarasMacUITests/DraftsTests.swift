import AitvarasCore
import AppKit
@testable import AitvarasMacUI
import SwiftUI
import XCTest

/// One unsent message per chat (chat.md, "Drafts").
@MainActor
final class DraftsTests: XCTestCase {
    private var directory: URL!
    private var clis: StandInCLIs!

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-drafts-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        clis = try StandInCLIs(in: directory)
    }

    override func tearDown() async throws {
        clis.remove()
        try? FileManager.default.removeItem(at: directory)
    }

    private func open(in folder: URL? = nil) async throws -> AppSession {
        let session = try await AppSession.open(
            database: (folder ?? directory).appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        let loaded = await session.firstContent(within: .seconds(20))
        XCTAssertTrue(loaded)
        return session
    }

    /// Ask chosen for a new chat isn't Auto again because the user looked at
    /// something else; nobody leaves the sandbox by changing the agent.
    func testANewChatsModeStaysWithItsText() async throws {
        let session = try await open()
        session.select(.newChat(project: nil))
        let draft = session.draft
        draft.text = "Plan the garden"
        draft.choose(.mode(.ask), on: .mac, onPi: true)
        session.select(.activity)
        session.select(.newChat(project: nil))
        session.draft.forgetUnusedMode()
        XCTAssertEqual(session.draft.mode(on: .mac, onPi: false), .mode(.ask))
        // Another device's usual mode may be Full access, so Ask goes along.
        draft.settleMode(on: .device("d"), onPi: true)
        XCTAssertEqual(draft.mode(on: .device("d"), onPi: true), .mode(.ask))
        draft.text = " "
        draft.forgetUnusedMode()
        XCTAssertNil(draft.mode(on: .mac, onPi: true))

        // Never on another device or outside Pi's sandbox, also where nothing
        // told the draft that they changed while another chat was open.
        draft.choose(.fullAccess(open: false), on: .device("d"), onPi: true)
        XCTAssertNotNil(draft.mode(on: .device("d"), onPi: true))
        XCTAssertNil(draft.mode(on: .device("d"), onPi: false))
        XCTAssertNil(draft.mode(on: .mac, onPi: true))
        // Changing back doesn't bring it back.
        draft.settleMode(on: .device("d"), onPi: false)
        XCTAssertNil(draft.mode(on: .device("d"), onPi: true))
        // What was chosen before it comes back, whatever its length.
        draft.choose(.mode(.ask), on: .mac, onPi: false)
        draft.choose(.fullAccess(open: false), on: .mac, onPi: false)
        draft.choose(.fullAccess(open: true), on: .mac, onPi: false)
        XCTAssertEqual(draft.mode(on: .mac, onPi: false), .fullAccess(open: true))
        draft.settleMode(on: .device("d"), onPi: false)
        XCTAssertEqual(draft.mode(on: .device("d"), onPi: false), .mode(.ask))

        // So does ending Full access; else the usual mode, never Full access.
        draft.choose(.fullAccess(open: true), on: .mac, onPi: false)
        draft.endFullAccess(usually: .auto, on: .mac, onPi: false)
        XCTAssertEqual(draft.mode(on: .mac, onPi: false), .mode(.ask))
        draft.choose(nil, on: .mac, onPi: false)
        draft.choose(.fullAccess(open: false), on: .mac, onPi: false)
        draft.endFullAccess(usually: .auto, on: .mac, onPi: false)
        XCTAssertNil(draft.mode(on: .mac, onPi: false))
        for (onPi, ended) in [(false, ChatMode.auto), (true, .ask)] {
            draft.choose(nil, on: .mac, onPi: onPi)
            draft.endFullAccess(usually: .fullAccess, on: .mac, onPi: onPi)
            XCTAssertEqual(draft.mode(on: .mac, onPi: onPi), .mode(ended))
        }
        await session.close()
    }

    /// Ask chosen for a new chat doesn't turn into a usual Full access when
    /// the app closes or crashes; Full access itself is chosen again.
    func testANewChatsModeSurvivesARestartButNotFullAccess() async throws {
        var session = try await open()
        session.draft.text = "Plan the garden"
        session.draft.choose(.mode(.ask), on: .device("d"), onPi: true)
        await session.close()

        session = try await open()
        XCTAssertEqual(session.draft.pick, NewChatPick())
        XCTAssertEqual(session.draft.mode(on: .mac, onPi: false), .mode(.ask))
        session.draft.choose(.fullAccess(open: true), on: .mac, onPi: false)
        await session.close()

        session = try await open()
        XCTAssertEqual(session.draft.text, "Plan the garden")
        XCTAssertNil(session.draft.mode(on: .mac, onPi: false))
        await session.close()
    }

    /// Written while a local model was the default: a cloud agent as the new
    /// one doesn't get it, also after a restart. Without text there is nothing
    /// to keep.
    func testTextForALocalDefaultStaysLocal() async throws {
        var session = try await open()
        let general = try XCTUnwrap(session.generalProjectId)
        let local = ModelChoice(agent: .pi, model: "", effort: "")
        let cloud = ModelChoice(agent: .claudeCode, model: "", effort: "")
        for (text, stays) in [("", false), ("Plan the garden", true)] {
            session.draft.pick = NewChatPick()
            session.draft.text = text
            // In one go: the core's own list has no Pi in a test.
            session.agents = Self.withPi
            session.useNewChatDefault(local, in: general)
            XCTAssertNil(session.draft.pick.choice)
            XCTAssertEqual(session.keptPick(session.draft).choice?.agent, stays ? .pi : nil)
            session.useNewChatDefault(cloud, in: general)
            XCTAssertEqual(session.draft.pick.choice?.agent, stays ? .pi : nil)
        }
        await session.close()

        session = try await open()
        XCTAssertEqual(session.draft.text, "Plan the garden")
        XCTAssertEqual(session.draft.pick.choice?.agent, .pi)
        session.useNewChatDefault(cloud, in: general)
        XCTAssertEqual(session.newChoice(session.draft.pick, in: nil, on: .mac).agent, .pi)
        await session.close()
    }

    /// The app closed while the local model was still the default.
    func testWhatIsSavedNamesTheLocalDefault() async throws {
        let saved = Saved()
        let drafts = Drafts { _, _, _, pick in await saved.set(pick) }
        var pick = NewChatPick()
        pick.pick(ModelChoice(agent: .pi, model: "server/a", effort: ""), on: .mac)
        drafts.kept = { _ in pick }
        drafts[.newChat(project: nil)].text = "Plan the garden"
        await drafts.close()
        let stored = await saved.pick
        XCTAssertEqual(stored.map { NewChatPick($0) }, pick)
    }

    private actor Saved {
        private(set) var pick: DraftPick?
        func set(_ pick: DraftPick?) { self.pick = pick }
    }

    private static let withPi = AgentsView(
        accounts: [], clis: [], logins: [], pi: BundledPi(version: "1", found: true), programs: [])

    /// A saved Full access, from wherever it came, isn't taken up.
    func testAStoredFullAccessIsRefused() {
        let draft = Draft(.newChat(project: nil))
        draft.restore(DraftPick(device: nil, choice: nil, mode: .fullAccess))
        XCTAssertNil(draft.mode(on: .mac, onPi: false))
        draft.choose(.fullAccess(open: true), on: .mac, onPi: false)
        XCTAssertNil(draft.stored(draft.pick))
    }

    /// The files are on one device only and it isn't there: the chat waits
    /// and says why, also when the user picked no device.
    func testAProjectOnOneDeviceWaitsForIt() async throws {
        let session = try await open()
        func garden(_ storage: ProjectStorage?) -> ProjectRow {
            ProjectRow(
                id: "garden", name: "Garden", isGeneral: false, folder: "/home/user/garden", mode: .auto,
                storage: storage, runsOn: nil, mirrors: nil)
        }
        session.projects.apply([.insert(index: 1, row: garden(nil))])
        XCTAssertNil(session.newChatProblem(NewChatPick(), in: "garden"))
        session.projects.apply([.update(index: 1, row: garden(.oneDevice(device: "a")))])
        XCTAssertEqual(session.newChatPlace(NewChatPick(), in: "garden"), .device("a"))
        XCTAssertEqual(
            session.newChatNotice(NewChatPick(), in: "garden"),
            "Another device can't be reached now. The message waits.", "no other device has the files")
        var pick = NewChatPick()
        pick.choose(.device("b"))
        XCTAssertEqual(
            session.newChatNotice(pick, in: nil),
            "Another device can't be reached now. The message waits; you can also choose another device.")
        await session.close()
    }

    private func until(_ what: String, _ done: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !done() {
            guard ContinuousClock.now < deadline else { return XCTFail("timed out: \(what)") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    private func startChat(_ session: AppSession, _ text: String) async throws -> String {
        session.select(.newChat(project: nil))
        let started = await session.startChat(in: nil, agent: .codex, text: text)
        XCTAssertTrue(started, session.lastError ?? "")
        return try XCTUnwrap(session.openChat?.id)
    }

    /// The app was killed: nothing was closed or flushed. A copy of the files
    /// as they are while it runs is what the next start finds then.
    func testACrashKeepsChatsDraftsAndWhatWasPicked() async throws {
        let running = try await open()
        let chat = try await startChat(running, "One")
        running.draft.text = "For the chat"
        running.select(.newChat(project: nil))
        running.draft.text = "For a new one"
        running.draft.pick.pick(ModelChoice(agent: .codex, model: "example", effort: "low"), on: .mac)
        let pick = running.draft.pick
        for _ in 0..<1000 {
            let stored = try await running.core.drafts()
            if stored.count == 2, stored.contains(where: { $0.pick != nil }) { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let crashed = directory.appendingPathComponent("crashed", isDirectory: true)
        try FileManager.default.createDirectory(at: crashed, withIntermediateDirectories: true)
        for name in ["core.sqlite", "core.sqlite-wal"] {
            try FileManager.default.copyItem(
                at: directory.appendingPathComponent(name), to: crashed.appendingPathComponent(name))
        }
        await running.close()

        let session = try await open(in: crashed)
        XCTAssertTrue(session.chats.rows.contains { $0.id == chat })
        session.select(.chat(chat))
        XCTAssertEqual(session.draft.text, "For the chat")
        session.select(.newChat(project: nil))
        XCTAssertEqual(session.draft.text, "For a new one")
        XCTAssertEqual(session.draft.pick, pick)
        await session.close()
    }

    func testEachChatAndEachProjectHasItsOwnDraftAcrossARestart() async throws {
        var session = try await open()
        let project = try await session.core.createProject(name: "Garden")
        try await until("the project") { session.projects.rows.contains { $0.id == project.id } }
        let first = try await startChat(session, "One")
        let second = try await startChat(session, "Two")

        session.select(.chat(first))
        session.draft.text = "For the first"
        let file = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-draft-\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        session.attach(files: [file], to: session.draft)
        // The file is still being added when another chat opens.
        session.select(.chat(second))
        XCTAssertEqual(session.draft.text, "")
        XCTAssertTrue(session.draft.staged.isEmpty)
        try await until("the file") { !session.drafts[.chat(id: first)].ready.isEmpty }
        XCTAssertTrue(session.draft.staged.isEmpty)
        XCTAssertEqual(session.drafts.chats, [first])

        session.select(.newChat(project: nil))
        session.draft.text = "New in General"
        session.select(.newChat(project: project.id))
        XCTAssertEqual(session.draft.text, "")
        session.draft.text = "New in Garden"
        // General by its own ID is the same place.
        session.select(.newChat(project: session.generalProjectId))
        XCTAssertEqual(session.draft.text, "New in General")
        // A copy of a chat has its chat's draft.
        session.select(.mirror(first))
        XCTAssertEqual(session.draft.text, "For the first")
        await session.close()

        session = try await open()
        XCTAssertEqual(session.drafts.chats, [first])
        XCTAssertEqual(session.draft.text, "New in General")
        session.select(.newChat(project: project.id))
        XCTAssertEqual(session.draft.text, "New in Garden")
        session.select(.chat(first))
        XCTAssertEqual(session.draft.text, "For the first")
        XCTAssertEqual(session.draft.staged.map(\.name), [file.lastPathComponent])
        let copy = try XCTUnwrap(session.draft.staged.first?.core?.path)
        XCTAssertEqual(try Data(contentsOf: URL(filePath: copy)), Data("hello".utf8))

        // Emptied by the user: nothing is left.
        session.draft.text = " "
        session.removeStaged(session.draft.staged[0].id)
        XCTAssertTrue(session.drafts.chats.isEmpty)
        await session.close()
        session = try await open()
        session.select(.chat(first))
        XCTAssertEqual(session.draft.text, "")
        await session.close()
    }

    /// What was written for a subchat of a chat on a local model stays on it
    /// when the parent changes to a cloud agent. Without text it follows.
    func testASubchatsTextStaysOnItsParentsLocalModel() async throws {
        let session = try await open()
        let id = try await startChat(session, "One")
        try await until("the chat") { session.chats.rows.contains { $0.id == id } }
        func parent(on agent: ChatAgent, _ model: String) throws {
            var row = try XCTUnwrap(session.chats.rows.first { $0.id == id })
            (row.agent, row.model) = (agent, model)
            session.chats.apply([.reset(chats: [row])])
        }
        try parent(on: .pi, "server/a")
        let draft = session.drafts[.newSubchat(parent: id)]
        // What a save does, without one: the core's own rows arrive meanwhile.
        XCTAssertNil(session.drafts.kept(draft).choice)
        draft.text = "Private notes"
        XCTAssertEqual(session.drafts.kept(draft).choice?.agent, .pi)
        try parent(on: .claudeCode, "opus")
        XCTAssertEqual(draft.pick.choice?.agent, .pi)
        XCTAssertEqual(draft.pick.choice?.model, "server/a")
        // Also while the parent's device is away and only its copy is here.
        var away = try XCTUnwrap(session.chats.rows.first { $0.id == id })
        (away.id, away.agent, away.model) = ("away", .pi, "")
        session.mirrors.apply([.reset(chats: [MirroredChat(chat: away, owner: "laptop", ownerName: "Laptop", branch: nil)])])
        let other = session.drafts[.newSubchat(parent: "away")]
        other.text = "Private notes"
        XCTAssertEqual(session.drafts.kept(other).choice?.agent, .pi)
        // The copy has no model; what the device last said does.
        var known = away
        known.model = "server/b"
        XCTAssertEqual(AppSession.localChoice(of: away, lastKnown: known).model, "server/b")
        known.agent = .codex
        XCTAssertEqual(AppSession.localChoice(of: away, lastKnown: known).agent, .pi)
        await session.close()
    }

    /// What was written for a local model doesn't go to a cloud agent
    /// because the app was closed in between.
    func testANewChatsPickSurvivesARestart() async throws {
        var session = try await open()
        let local = ModelChoice(agent: .pi, model: "server/a", effort: "", account: nil)
        let cloud = ModelChoice(agent: .claudeCode, model: "opus", effort: "high", account: "claude:work")
        session.draft.text = "Plan the garden"
        await session.drafts.close()
        // Picked after the text was saved.
        session.draft.pick.pick(local, on: .mac)
        await session.close()

        session = try await open()
        XCTAssertEqual(session.draft.text, "Plan the garden")
        XCTAssertEqual(session.newChoice(session.draft.pick, standard: cloud, on: .mac), local)
        // Also with a device of its own, and an account.
        session.draft.pick.pick(cloud, on: .device("a"))
        session.draft.pick.choose(.mac)
        let pick = session.draft.pick
        await session.close()

        session = try await open()
        XCTAssertEqual(session.draft.pick, pick)
        // Only a device was picked, and it isn't there: the message waits for
        // it instead of going to this Mac's agent. Once it's there, the chat
        // starts on what this Mac's default says, a local model here.
        let general = try XCTUnwrap(session.generalProjectId)
        try await session.core.rememberChatChoice(projectId: general, settingId: "chats.agent", value: "pi")
        session.draft.pick = NewChatPick()
        session.draft.pick.choose(.device("a"))
        await session.close()

        session = try await open()
        XCTAssertEqual(session.newChatPlace(session.draft.pick, in: nil), .device("a"))
        XCTAssertEqual(session.newChatProblem(session.draft.pick, in: nil), "Another device can't be reached now.")
        XCTAssertFalse(session.canStartNewChat(session.draft.pick, in: nil))
        await session.loadNewChatDefault(for: nil)
        XCTAssertFalse(session.canStartNewChat(session.draft.pick, in: nil))
        XCTAssertEqual(session.newChoice(session.draft.pick, in: nil, on: .device("a")).agent, .pi)
        session.draft.pick.choose(.mac)
        XCTAssertNil(session.newChatProblem(session.draft.pick, in: nil))
        XCTAssertTrue(session.canStartNewChat(session.draft.pick, in: nil))
        XCTAssertNil(session.newChatProblem(NewChatPick(), in: nil))

        await session.close()

        // Nothing is sent before the default is known: it may be local.
        session = try await open()
        XCTAssertFalse(session.canStartNewChat(session.draft.pick, in: nil))
        XCTAssertTrue(session.canStartNewChat({ var pick = NewChatPick(); pick.pick(cloud, on: .mac); return pick }(), in: nil))
        await session.loadNewChatDefault(for: nil)
        XCTAssertTrue(session.canStartNewChat(session.draft.pick, in: nil))

        // Started or given up: the next one follows the defaults.
        session.draft.text = ""
        session.draft.pick = NewChatPick()
        await session.close()
        session = try await open()
        XCTAssertEqual(session.draft.pick, NewChatPick())
        await session.close()
    }

    func testOnlyASentMessageLeavesItsOwnDraftWhateverChatIsOpen() async throws {
        let session = try await open()
        let first = try await startChat(session, "One")
        let second = try await startChat(session, "Two")
        session.drafts[.chat(id: second)].text = "Same text"
        session.select(.chat(first))
        let draft = session.draft
        draft.text = "Same text"
        let refused = StagedAttachment(name: "big.bin", state: .refused("Too large"))
        draft.staged = [refused]

        // Refused after the user went to another chat.
        await draft.send { message, _ in
            XCTAssertEqual(message, "Same text")
            session.select(.chat(second))
            XCTAssertFalse(session.draft.sending, "the other chat can send")
            return false
        }.value
        XCTAssertEqual(draft.text, "Same text")
        XCTAssertEqual(draft.staged, [refused])
        XCTAssertFalse(draft.sending)

        // Sent after the user went to another chat.
        session.select(.chat(first))
        await draft.send { _, _ in
            session.select(.chat(second))
            return true
        }.value
        XCTAssertEqual(draft.text, "")
        XCTAssertTrue(draft.staged.isEmpty)
        XCTAssertEqual(session.draft.text, "Same text")
        XCTAssertEqual(session.drafts.chats, [second])

        // What was typed while it went out stays.
        draft.text = "Sent"
        await draft.send { _, _ in
            draft.text = "Next"
            return true
        }.value
        XCTAssertEqual(draft.text, "Next")
        await session.close()
    }

    private func sendNew(_ session: AppSession, during: @escaping @MainActor (Draft) -> Void) async {
        let draft = session.draft
        await draft.send { text, files in
            Task { @MainActor in during(draft) }
            return await session.startChat(
                from: draft, in: nil, on: .mac, agent: .codex, text: text, mode: nil, worktree: false,
                attachments: files, model: nil, effort: nil, account: nil)
        }.value
    }

    func testWhatIsAddedWhileANewChatStartsGoesAlongUnlessTheUserLeft() async throws {
        let session = try await open()
        let other = try await startChat(session, "Other")

        session.select(.newChat(project: nil))
        session.draft.text = "Fix X"
        let late = StagedAttachment(name: "late.txt", state: .staging)
        await sendNew(session) {
            $0.text = "Fix X and Y"
            $0.staged.append(late)
        }
        let started = try XCTUnwrap(session.openChat?.id, session.lastError ?? "")
        XCTAssertNotEqual(started, other)
        XCTAssertEqual(session.draft.text, "Fix X and Y")
        XCTAssertEqual(session.draft.staged, [late])
        XCTAssertTrue(session.drafts.holding(late.id) === session.draft)
        XCTAssertEqual(session.drafts[.newChat(project: nil)].text, "")
        XCTAssertTrue(session.drafts[.newChat(project: nil)].staged.isEmpty)

        // The user went to another chat: they stay there, and what was
        // added stays where it was typed.
        session.select(.newChat(project: nil))
        session.draft.text = "Third"
        await sendNew(session) {
            $0.text = "Third and more"
            session.select(.chat(other))
        }
        XCTAssertEqual(session.openChat?.id, other)
        XCTAssertEqual(session.draft.text, "")
        XCTAssertEqual(session.drafts[.newChat(project: nil)].text, "Third and more")
        await session.close()
    }

    func testFilesAddedAroundAStartEndUpInTheNewChat() async throws {
        let session = try await open()
        let file = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-draft-\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }

        // Nothing added: the sent message doesn't show up again.
        session.draft.text = "First"
        await sendNew(session) { _ in }
        XCTAssertNotNil(session.openChat)
        XCTAssertEqual(session.draft.text, "")

        // Added during the start, and with a picker that was still open.
        session.select(.newChat(project: nil))
        session.draft.text = "Second"
        let old = session.draft
        await sendNew(session) { session.attach(files: [file], to: $0) }
        XCTAssertNotNil(session.openChat)
        session.attach(files: [file], to: old)
        XCTAssertEqual(session.draft.staged.count, 2)
        try await until("the files") { session.draft.ready.count == 2 }
        XCTAssertTrue(session.draft.staged.allSatisfy { $0.core?.path.map(FileManager.default.fileExists) == true })

        // The next new chat starts with nothing, and works as before.
        session.select(.newChat(project: nil))
        XCTAssertTrue(session.draft.staged.isEmpty)
        XCTAssertFalse(session.draft === old)
        session.draft.text = "Third"
        await session.close()
        let again = try await open()
        XCTAssertEqual(again.draft.text, "Third")
        await again.close()
    }

    func testAnEditThatEndsGoesToTheChatItWasIn() async throws {
        let session = try await open()
        let first = try await startChat(session, "One")
        let second = try await startChat(session, "Two")
        session.drafts[.chat(id: first)].text = "Rest"
        session.keepTyped("Edited", in: first)
        session.keepTyped(nil, in: first)
        session.keepTyped("Nowhere", in: nil)
        XCTAssertEqual(session.drafts[.chat(id: first)].text, "Edited\nRest")
        XCTAssertEqual(session.drafts[.chat(id: second)].text, "")
        await session.close()
    }

    func testAFailedSaveIsTriedAgainAndSavesNeverOvertake() async throws {
        let saves = Saves()
        let drafts = Drafts { place, text, _, _ in try await saves.save(text) }
        var reported = 0
        drafts.report = { _ in reported += 1 }
        drafts.load({ try await Task.sleep(for: .milliseconds(20))
            return [ChatDraft(place: .chat(id: "a"), text: "Stored", attachments: [], pick: nil)]
        }, then: {})
        // Typed before the stored draft arrived: neither is lost.
        let draft = drafts[.chat(id: "a")]
        draft.text = "typed"
        drafts.flush()
        await drafts.close()
        XCTAssertEqual(draft.text, "Stored\ntyped")
        XCTAssertEqual(reported, 1)
        var saved = await saves.saved
        XCTAssertEqual(saved.last, nil, "the first save failed")
        await drafts.close()
        saved = await saves.saved
        XCTAssertEqual(saved.last, "Stored\ntyped")
    }

    func testUndoStaysInItsChatsField() async throws {
        let session = try await open()
        try await session.core.addAgent(agent: .codex, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        let first = try await startChat(session, "One")
        let second = try await startChat(session, "Two")
        session.select(.chat(first))
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 800, height: 600), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: ChatPane(session: session))
        window.contentView = host
        func field(in view: NSView) -> NSTextView? {
            if let text = view as? NSTextView, text.isEditable { return text }
            return view.subviews.lazy.compactMap { field(in: $0) }.first
        }
        func shown() -> NSTextView? {
            host.layoutSubtreeIfNeeded()
            return field(in: host)
        }
        try await until("the field") { shown() != nil }
        let one = try XCTUnwrap(shown())
        one.insertText("Private to one", replacementRange: NSRange(location: 0, length: 0))
        XCTAssertEqual(session.draft.text, "Private to one")
        session.select(.chat(second))
        try await until("an empty field") { shown().map { $0 !== one && $0.string.isEmpty } ?? false }
        shown()?.undoManager?.undo()
        XCTAssertEqual(shown()?.string, "")
        session.select(.chat(first))
        try await until("the text again") { shown()?.string == "Private to one" }
        window.close()
        await session.close()
    }
}

private actor Saves {
    private(set) var saved: [String] = []
    private var failed = false

    func save(_ text: String) throws {
        if !failed {
            failed = true
            throw CoreError.Storage(message: "disk full")
        }
        saved.append(text)
    }
}
