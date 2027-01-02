import AitvarasCore
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// The app's session against the real core (the Rust library), end to end.
@MainActor
final class SessionTests: XCTestCase {
    private var directory: URL!
    private var session: AppSession!
    private var clis: StandInCLIs!
    private var window: NSWindow!

    override func setUp() async throws {
        _ = NSApplication.shared
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("aitvaras-session-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        clis = try StandInCLIs(in: directory)
        session = try await AppSession.open(
            database: directory.appendingPathComponent("core.sqlite"),
            notifier: MacNotifier(enabled: false), agentsEnabled: false)
        let loaded = await session.firstContent(within: .seconds(10))
        XCTAssertTrue(loaded, "every screen sends its first content")
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 500),
            styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = session.activity.scrollView
    }

    override func tearDown() async throws {
        await session.close()
        session = nil
        clis.remove()
        try? FileManager.default.removeItem(at: directory)
    }

    /// Waits for main-thread deliveries until `condition` holds.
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

    /// The dialog's answer deletes the chat; no card waits, and the user stays
    /// where they are or gets a new chat in the same project.
    func testDeletingAChatKeepsTheUserWhereTheyAre() async throws {
        let project = try await session.core.createProject(name: "Garden")
        try await until("the project") { session.projects.rows.contains { $0.id == project.id } }
        for text in ["First", "Second"] {
            _ = await session.startChat(in: project.id, agent: .codex, text: text)
        }
        try await until("both chats") { session.chats(in: project.id).count == 2 }
        // Without its CLI the turn ends by itself, or it is stopped first.
        let rows = session.chats(in: project.id)
        let (other, open) = (rows[0], rows[1])
        session.select(open.selection)

        session.chatDeletion = other
        XCTAssertNotNil(session.deletion(of: other)?.possible)
        await session.delete(other, stop: true)
        XCTAssertNil(session.lastError)
        XCTAssertNil(session.chatDeletion)
        XCTAssertEqual(session.selection, open.selection)

        await session.delete(open, stop: true)
        XCTAssertEqual(session.selection, .newChat(project: project.id))
        try await until("the chats are gone") { session.chats(in: project.id).isEmpty }
        XCTAssertNil(session.deletion(of: open))
        XCTAssertTrue(session.approvals.rows.isEmpty)
    }

    /// What was last used on another device counts there, also with an account
    /// this Mac doesn't have.
    func testAChoiceForAnotherDeviceIsTheNextChatsToo() async throws {
        let project = try await session.core.createProject(name: "Garden")
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        let picked = ModelChoice(agent: .claudeCode, model: "opus", effort: "high", account: "claude@work")
        await session.remember(picked, in: project.id, on: .device("server"))
        await session.loadNewChatDefault(for: project.id)
        XCTAssertEqual(session.newChatDefault(for: project.id, on: .device("server"))?.account, "claude@work")
        // Here another account of the same agent stands in, and shows.
        XCTAssertEqual(session.newChatDefault(for: project.id)?.agent, .claudeCode)
        XCTAssertNotEqual(session.newChatDefault(for: project.id)?.account, "claude@work")
    }

    /// A chat kept on a version doesn't make that version the project's.
    func testOnlyTheEffortOfAChatElsewhereIsRemembered() async throws {
        let project = try await session.core.createProject(name: "Garden")
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        let server = Place.device("server")
        await session.remember(ModelChoice(agent: .claudeCode, model: "opus", effort: "high"), in: project.id, on: server)
        var row = GallerySample.chat("c", "Kept", "chat", .seen).chat
        row.agent = .claudeCode
        row.model = "opus-old"
        let picked = ModelChoice(agent: .claudeCode, model: "opus-old", effort: "low")
        await session.remember(picked, in: project.id, on: server, instead: row)
        await session.loadNewChatDefault(for: project.id)
        let next = session.newChatDefault(for: project.id)
        XCTAssertEqual([next?.model, next?.effort], ["opus", "low"])
        // Another model is a choice of its own.
        row.model = "sonnet"
        await session.remember(picked, in: project.id, on: server, instead: row)
        await session.loadNewChatDefault(for: project.id)
        XCTAssertEqual(session.newChatDefault(for: project.id)?.model, "opus-old")
    }

    func testProjectDeletionConfirmationCountsOnlyMemoriesGoingToTrash() async throws {
        let project = try await session.core.createProject(name: "Garden")
        let scope = MemoryScopeInput.project(projectId: project.id)
        let active = try await session.core.addMemory(input: NewMemoryInput(
            title: "Current note", text: "A useful detail", scope: scope,
            alwaysKnown: false, sensitive: false))
        let trashed = try await session.core.addMemory(input: NewMemoryInput(
            title: "Old note", text: "Another detail", scope: scope,
            alwaysKnown: false, sensitive: true))
        try await session.core.trashMemory(memoryId: trashed)

        session.requestProjectDeletion(project)
        try await until("project deletion confirmation") { session.projectDeletion != nil }
        let card = try XCTUnwrap(session.projectDeletion)
        XCTAssertEqual(card.memoryMessage, "1 memory will move to Trash.")
        session.answerProjectDeletion(card, approve: false)
        try await until("a denied confirmation") { session.projectDeletion == nil }
        let unchanged = try await session.core.memoriesInProject(projectId: project.id)
        XCTAssertEqual(unchanged, 1)

        session.requestProjectDeletion(project)
        try await until("the new confirmation") { session.projectDeletion != nil }
        let next = try XCTUnwrap(session.projectDeletion)
        XCTAssertNotEqual(card.id, next.id)
        session.answerProjectDeletion(next, approve: true)
        try await until("the project is gone") {
            !session.projects.rows.contains { $0.id == project.id } && session.projectDeletion == nil
        }
        let remaining = try await session.core.memoriesInProject(projectId: project.id)
        XCTAssertEqual(remaining, 0)
        session.memory.filter.state = .trash
        try await until("the memory can still be restored from Trash") {
            session.memory.rows.rows.contains { row in
                if case .memory(let item) = row.item, case .trashed = item.state {
                    return item.id == active
                }
                return false
            }
        }
    }

    /// A dictated first message starts its chat only once it is text. Who
    /// opened another chat since they pressed Send stays there.
    func testAChatThatStartsLaterDoesNotPullTheUserAway() async throws {
        try await until("General") { session.generalProjectId != nil }
        _ = await session.startChat(in: nil, agent: .codex, text: "The one being read")
        let read = try XCTUnwrap(session.openChat)
        let started = await session.startChat(
            from: session.drafts[.newChat(project: nil)], in: nil, on: .mac, agent: .codex, text: "Dictated", mode: nil,
            worktree: false, attachments: [], model: nil, effort: nil, account: nil, shown: .newChat(project: nil))
        XCTAssertTrue(started)
        XCTAssertEqual(session.openChat?.id, read.id)
    }

    func testFindAndSidebarUseStoredRowsAndOnlyJumpOnRequest() async throws {
        try await until("General") { session.generalProjectId != nil }
        let project = try XCTUnwrap(session.generalProjectId)
        _ = await session.startChat(in: nil, agent: .codex, text: "Café notes")
        let first = try XCTUnwrap(session.openChat)
        try await until("first message") { first.transcript.window.rows.count == 2 }
        window.contentView = first.transcript.scrollView
        let find = session.find
        find.open(first)
        find.query = "older query"
        find.query = "CAFE"
        try await until("initial hit") { find.rows == [1] }
        XCTAssertNil(first.transcript.findSeq)
        XCTAssertTrue(first.transcript.state.isFollowing)
        _ = await session.send("Another café")
        try await until("second hit") { find.rows == [1, 3] }
        XCTAssertTrue(first.transcript.state.isFollowing)
        XCTAssertNil(first.transcript.findSeq)
        find.step(back: true)
        try await until("previous wraps") { first.transcript.findSeq == 3 }
        XCTAssertEqual(find.position, "2 of 2")
        find.step()
        try await until("next wraps") { first.transcript.findSeq == 1 }
        XCTAssertEqual(find.position, "1 of 2")
        // Simulate an earlier excerpt while the selected row still matches.
        first.transcript.showMatch(1, preview: "Café pending")
        find.refresh()
        try await until("refreshed excerpt") { !find.searching }
        guard case .text(let excerpt) = first.transcript.layout(ofRow: 0).parts.first else {
            return XCTFail("missing excerpt")
        }
        XCTAssertTrue(excerpt.string.contains("Café notes"))
        session.select(.newChat(project: nil))
        XCTAssertNil(first.transcript.findSeq)
        _ = await session.startChat(in: nil, agent: .codex, text: "Another topic")
        let second = try XCTUnwrap(session.openChat)
        find.open(second)
        find.query = "cafe"
        try await until("no hit in the second chat") { !find.searching }
        XCTAssertTrue(find.rows.isEmpty)
        session.search.query = "cafe"
        try await until("sidebar results") { session.search.hits[first.id]?.count == 2 }
        XCTAssertEqual(session.search.hits.count, 1)
        try await until("the excerpt") { session.search.excerpts[first.id] == "Café notes" }
        // A title is found without a message that matches.
        let model = SidebarModel(
            projects: [GallerySample.project("p", "Garden", "leaf", [GallerySample.chat("t", "The CAFÉ’s menu", "chat", .seen)]),
                       .init(row: try XCTUnwrap(session.projects.rows.first), chats: session.chats(in: project))],
            selection: .activity, marks: { _ in RowMarks() }, now: .now)
        let found = QuickSearch.hits(model, session.search)
        XCTAssertEqual(found.titles.first?.chat.chat.id, "t")
        XCTAssertNil(found.titles.first?.seq)
        XCTAssertEqual(found.messages.map(\.chat.chat.id), [first.id])
        XCTAssertEqual(found.messages.first?.excerpt, "Café notes")
        let placed = try XCTUnwrap(session.chats(in: project).first { $0.chat.id == first.id })
        session.openMatch(placed, seq: 1)
        try await until("jump from sidebar") { self.session.openChat?.transcript.findSeq == 1 }
        XCTAssertEqual(session.openChat?.id, first.id)
        XCTAssertEqual(find.position, "1 of 2")
        let controls = HStack(alignment: .top, spacing: 0) {
            SidebarView(session: session, appearance: .shared).frame(width: 248, height: 360)
            ChatFindBar(finder: find).frame(width: 420)
        }
        for dark in [false, true] {
            let picture = try Snapshots.render(controls, width: 668, dark: dark)
            XCTAssertEqual(picture.pixelsHigh, 720, "controls fit beside a short sidebar")
        }
        find.close()
        XCTAssertNil(session.openChat?.transcript.findSeq)
    }

    /// When a device goes offline or comes back, its open chat changes
    /// between the live chat and the copy, which have the same ID: the
    /// pane shows the new transcript, and an unsent message survives.
    func testSwitchingBetweenAChatAndItsCopyShowsItsTranscriptAndKeepsTheDraft() async throws {
        let id = "01a25cc8-39c0-768a-a5cc-140b3bf4df27"
        // Without an agent, Add Agent… stands where the message field is.
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        session.select(.chat(id))
        let host = NSHostingView(rootView: ChatPane(session: session))
        window.contentView = host
        func all<V: NSView>(_ type: V.Type, in view: NSView) -> [V] {
            view.subviews.flatMap { (($0 as? V).map { [$0] } ?? []) + all(type, in: $0) }
        }
        func shows(_ chat: OpenChat) -> Bool {
            host.layoutSubtreeIfNeeded()
            return all(NSScrollView.self, in: host).contains { $0 === chat.transcript.scrollView }
        }
        func message() -> String? {
            host.layoutSubtreeIfNeeded()
            return all(NSTextView.self, in: host).first { $0.isEditable }?.string
        }
        let live = try XCTUnwrap(session.openChat)
        try await until("the chat shows") { shows(live) }
        session.draft.text = "Half a thought"
        try await until("the message shows") { message() == "Half a thought" }
        XCTAssertNotNil(session.liftOpenChat)

        session.select(.mirror(id))
        let copy = try XCTUnwrap(session.openChat)
        XCTAssertTrue(copy.isMirror)
        XCTAssertNil(session.liftOpenChat, "a copy's own device lifts its mark")
        try await until("the copy shows") { shows(copy) && !shows(live) }

        session.select(.activity)
        session.select(.chat(id))
        let again = try XCTUnwrap(session.openChat)
        try await until("the chat shows again") { shows(again) && !shows(copy) }
        try await until("with the message") { message() == "Half a thought" }
    }

    /// #345: a message that waits here for a chat shows with its Delete
    /// also where no composer is: the project was deleted, or the chat is
    /// archived. It would be nowhere otherwise.
    func testAKeptMessageShowsWithoutAComposer() async throws {
        try await until("General") { session.generalProjectId != nil }
        _ = await session.startChat(in: nil, agent: .codex, text: "Hello")
        let chat = try XCTUnwrap(session.openChat)
        try await until("the end of the turn") { session.chats.rows.first?.state == .failed }
        let host = NSHostingView(rootView: ChatPane(session: session))
        window.contentView = host
        // The transcript ends above the bar, so its inset is the bar's height.
        func bar() -> CGFloat {
            host.layoutSubtreeIfNeeded()
            return chat.transcript.scrollView.contentInsets.bottom
        }
        func showsKept(_ what: String) async throws {
            chat.transcript.state.live.queue = []
            try await Task.sleep(for: .milliseconds(200))
            let empty = bar()
            XCTAssertGreaterThan(empty, 0, what)
            chat.transcript.state.live.queue = [
                QueuedMessage(id: "a", text: "Kept", held: false, waitingOn: "Server", undelivered: true)
            ]
            try await until("the message, \(what)", timeout: .seconds(5)) { bar() > empty + 15 }
            // One that waits on the chat's own device isn't this Mac's.
            chat.transcript.state.live.queue = [QueuedMessage(id: "b", text: "There", held: false, waitingOn: nil)]
            try await until("only what is kept here, \(what)", timeout: .seconds(5)) { bar() == empty }
        }

        let projects = session.projects.rows
        session.projects.apply([.reset(rows: [])])
        try await showsKept("without the project")

        session.projects.apply([.reset(rows: projects)])
        session.setArchived(true, for: chat.id, on: .mac)
        try await until("archived") { session.chats.rows.first?.archived == true }
        try await showsKept("archived")
        window.contentView = nil
    }

    /// The text of a dictation comes while the user types elsewhere, such as
    /// a password in the terminal: the keyboard stays there. Otherwise the
    /// message field has it.
    func testTheTextOfADictationTakesNoKeyboard() async throws {
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 600), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let terminal = TerminalTextView.make()
        terminal.frame = NSRect(x: 0, y: 500, width: 700, height: 100)
        let host = NSHostingView(rootView: ChatPane(session: session).frame(width: 700, height: 500))
        host.frame = NSRect(x: 0, y: 0, width: 700, height: 500)
        let content = NSView(frame: NSRect(x: 0, y: 0, width: 700, height: 600))
        content.addSubview(host)
        content.addSubview(terminal)
        window.contentView = content
        window.orderBack(nil)
        defer { window.close() }
        try await until("the message field has the keyboard") {
            host.layoutSubtreeIfNeeded()
            return window.firstResponder is PastingTextView
        }

        let place = session.draft.place
        func show(_ stage: DictationStage) {
            session.dictation.apply(DictationView(
                model: SpeechModel(name: "M", size: 1, state: .ready),
                recordings: [DictationRecording(id: "r1", place: place, seconds: 3, stage: stage)]))
        }
        func field() -> PastingTextView? {
            func find(in view: NSView) -> PastingTextView? {
                view as? PastingTextView ?? view.subviews.lazy.compactMap(find).first
            }
            host.layoutSubtreeIfNeeded()
            return find(in: host)
        }
        for typesElsewhere in [true, false] {
            show(.transcribing(send: false))
            try await until("the field is gone") { field() == nil }
            window.makeFirstResponder(typesElsewhere ? terminal : nil)
            show(.text(text: "said", changes: [], send: false))
            try await until("the field is back") { field() != nil }
            if typesElsewhere {
                try await Task.sleep(for: .milliseconds(300))
                XCTAssertTrue(window.firstResponder === terminal, "the keyboard left the terminal")
            } else {
                try await until("the message field has the keyboard") { window.firstResponder === field() }
            }
        }
    }

    /// A chat with something waiting opens at its end, the card fully in view
    /// above the message field: whether the card is there before the text,
    /// comes after it, or is a row of the transcript.
    func testAChatWithAWaitingCardOpensAtItsEnd() async throws {
        try await session.core.addAgent(agent: .claudeCode, name: "")
        try await until("the agent") { session.accounts(on: .mac)?.count == 1 }
        try await until("General") { session.generalProjectId != nil }
        _ = await session.startChat(in: nil, agent: .claudeCode, text: "Waiting")
        let id = try XCTUnwrap(session.openChat).id
        try await until("the end of the turn") { session.chats.rows.first?.state == .failed }
        window.contentView = NSHostingView(rootView: ChatPane(session: session).frame(width: 700, height: 500))
        window.orderBack(nil)
        defer { window.orderOut(nil) }

        let card = ApprovalCardView(
            id: "card", title: "Run a command", summary: "make test", detail: (1...6).map { "line \($0)" }.joined(separator: "\n"),
            warnings: ["It can change files"], projectName: "Garden", canAllowForProject: true, conversation: false, blocked: nil,
            createdMs: 1, chat: id)
        let question = TranscriptRow(seq: 41, item: .questions(
            request: "q", questions: [QuestionView(
                id: "q", prompt: "Which one?", options: [], multiple: false, freeText: true)],
            answered: false, actionable: true))
        var turn = GallerySample.activity(.waiting, entries: [], narration: "Looks at the notes")
        turn.first = 40
        turn.below = 40
        var asked = message(40)
        asked.item = .user(text: "Go", accepted: true, attachments: [])
        asked.activity = turn
        let rows = messages(1...39) + [asked]

        enum Order: CaseIterable { case cardFirst, cardLater, question, both }
        for order in Order.allCases {
            session.select(.activity)
            session.approvals.apply([.reset(cards: order == .cardFirst || order == .both ? [card] : [])])
            try await Task.sleep(for: .milliseconds(100))
            session.select(.chat(id))
            let chat = try XCTUnwrap(session.openChat)
            let shown = order == .question || order == .both ? rows + [question] : rows
            // In place of the chat's own few rows.
            try await until("its rows") { chat.transcript.state.hasLoaded }
            chat.transcript.apply([.reset(
                rows: shown, total: UInt64(shown.count), newer: 0, live: TranscriptLive(state: .needsYou), streaming: nil)])
            if order == .cardLater {
                try await Task.sleep(for: .milliseconds(150))
                session.approvals.apply([.reset(cards: [card])])
            }
            try await Task.sleep(for: .milliseconds(800))
            let table = chat.transcript.tableView
            let view = chat.transcript.scrollView.contentView.bounds
            XCTAssertEqual(table.numberOfRows, shown.count + (order == .question ? 0 : 1), "\(order)")
            let last = table.rect(ofRow: table.numberOfRows - 1)
            XCTAssertGreaterThan(chat.transcript.bottomInset, 50, "\(order)")
            XCTAssertTrue(chat.transcript.state.isFollowing, "\(order)")
            XCTAssertEqual(last.maxY, view.maxY - chat.transcript.bottomInset, accuracy: 1, "\(order)")
            // What is drawn, too: a row can still be where it was.
            let drawn = try XCTUnwrap(table.rowView(atRow: table.numberOfRows - 1, makeIfNecessary: false), "\(order)")
            XCTAssertEqual(drawn.frame.maxY, last.maxY, accuracy: 1, "\(order)")
            XCTAssertGreaterThan(last.height, 60, "\(order)")
        }
        window.contentView = nil
    }

    /// With agents off (as in isolated profiles), a chat still starts: the
    /// message is kept and the transcript says why nothing ran.
    func testAChatWithAgentsOffSaysSo() async throws {
        try await until("General") { session.generalProjectId != nil }
        XCTAssertEqual(session.selection, .newChat(project: nil))
        let started = await session.startChat(in: nil, agent: .codex, text: "Please tidy the notes")
        XCTAssertTrue(started)
        guard case .chat(let id, .mac) = session.selection, let chat = session.openChat else {
            return XCTFail("the new chat should be selected")
        }
        XCTAssertEqual(chat.id, id)
        try await until("the notice") { chat.transcript.window.rows.count == 2 }
        let rows = chat.transcript.window.rows
        XCTAssertEqual(rows[0].item, .user(text: "Please tidy the notes", accepted: false, attachments: []))
        guard case .marker(let text, .warning) = rows[1].item else {
            return XCTFail("\(rows[1].item)")
        }
        XCTAssertTrue(text.contains("turned off"), text)
        try await until("the chat's state") {
            session.chats.rows.first?.state == .failed
        }
        XCTAssertEqual(session.chats.rows.first?.title, "Tidy the notes")
        XCTAssertEqual(session.chats(in: session.generalProjectId!).map(\.place), [.mac])

        // Sending again works (the turn ended) and fails the same way.
        let sent = await session.send("Try again")
        XCTAssertTrue(sent)
        try await until("the second notice") { chat.transcript.window.rows.count == 4 }

        // A model its CLI doesn't list is refused, so nothing says that it applies next.
        let before = session.chats.rows.first?.model
        let changed = await session.setModel(ModelChoice(agent: .codex, model: "not-listed", effort: ""), for: chat)
        XCTAssertFalse(changed)
        XCTAssertNotNil(session.lastError)
        XCTAssertEqual(session.chats.rows.first?.model, before)

        // Back to a new chat: the transcript subscription closes.
        session.select(.newChat(project: nil))
        XCTAssertNil(session.openChat)
    }

    func testTranscriptAttachmentOpensTheLocalPreviewURL() async throws {
        try await until("General") { session.generalProjectId != nil }
        let project = try XCTUnwrap(session.generalProjectId)
        let bytes = Data("Preview check".utf8)
        let file = try await session.core.stageAttachmentData(name: "Example.txt", data: bytes)
        let id = try await session.core.startChatWith(
            projectId: project, agent: .claudeCode, text: "", mode: nil,
            worktree: false, attachments: [file.id], model: nil, effort: nil)
        session.select(.chat(id))
        let chat = try XCTUnwrap(session.openChat)
        try await until("the attachment row") { !chat.transcript.window.rows.isEmpty }
        let layout = chat.transcript.layout(ofRow: 0)
        guard case .attachments(let tiles, let open) = layout.parts.first else {
            return XCTFail("the attachment should be a tile")
        }
        let tile = try XCTUnwrap(tiles.first)
        XCTAssertEqual(tile.name, file.name)
        open(tile.id)
        try await until("the preview URL") { session.attachmentPreview != nil }
        let url = try XCTUnwrap(session.attachmentPreview)
        XCTAssertEqual(try Data(contentsOf: url), bytes)
    }

    /// A file the chat names opens in Quick Look only when it is a file in
    /// the chat's folder; a path out of it opens nothing.
    func testNamedFilesPreviewOnlyFromTheChatsFolder() async throws {
        try await until("General") { session.generalProjectId != nil }
        let project = try XCTUnwrap(session.generalProjectId)
        let folder = directory.appendingPathComponent("project", isDirectory: true)
        try FileManager.default.createDirectory(at: folder.appendingPathComponent("src"), withIntermediateDirectories: true)
        try Data("fn main() {}".utf8).write(to: folder.appendingPathComponent("src/main.rs"))
        try Data("secret".utf8).write(to: directory.appendingPathComponent("outside.txt"))
        try await session.core.setProjectFolder(projectId: project, folder: folder.path)
        let started = await session.startChat(in: nil, agent: .codex, text: "Look")
        XCTAssertTrue(started)

        session.preview(file: "../outside.txt")
        session.preview(file: directory.appendingPathComponent("outside.txt").path)
        session.preview(file: "src/main.rs:3")
        try await until("the preview URL") { session.attachmentPreview != nil }
        let url = try XCTUnwrap(session.attachmentPreview)
        XCTAssertEqual(url.resolvingSymlinksInPath().path, folder.appendingPathComponent("src/main.rs").resolvingSymlinksInPath().path)
    }

    func testRenamingAndArchivingKeepTheOpenChatSelected() async throws {
        let started = await session.startChat(in: nil, agent: .codex, text: "Tidy the notes")
        XCTAssertTrue(started)
        let chat = try XCTUnwrap(session.openChat)
        try await until("the idle chat after the failed launch") {
            session.summary(of: chat.id, on: .mac)?.state == .failed
        }

        session.rename(chat.id, on: .mac, title: "Reference notes")
        try await until("the new title") {
            session.summary(of: chat.id, on: .mac)?.title == "Reference notes"
        }
        session.setArchived(true, for: chat.id, on: .mac)
        try await until("the archive patch") {
            session.summary(of: chat.id, on: .mac)?.archived == true
        }
        XCTAssertEqual(session.selection, .chat(chat.id, on: .mac))
        XCTAssertTrue(session.openChat === chat)

        session.setArchived(false, for: chat.id, on: .mac)
        try await until("the unarchive patch") {
            session.summary(of: chat.id, on: .mac)?.archived == false
        }
        XCTAssertEqual(session.summary(of: chat.id, on: .mac)?.title, "Reference notes")
        XCTAssertNil(session.lastError)
    }

    func testChatModeCrossesTheBridgeAndIsRememberedForTheProject() async throws {
        XCTAssertEqual(session.projectMode(in: nil, on: .mac), .auto)
        let started = await session.startChat(in: nil, agent: .codex, text: "Tidy the notes", mode: .ask)
        XCTAssertTrue(started)
        let chat = try XCTUnwrap(session.openChat)
        try await until("the Ask chat and project mode") {
            session.summary(of: chat.id, on: .mac)?.state == .failed
                && session.summary(of: chat.id, on: .mac)?.mode == .ask
                && session.projectMode(in: nil, on: .mac) == .ask
        }

        await session.setMode(.fullAccess(open: false), for: chat)
        try await until("Full access and its sandbox state") {
            session.summary(of: chat.id, on: .mac)?.sandboxed == false
                && session.projectMode(in: nil, on: .mac) == .fullAccess
        }

        await session.setMode(.fullAccess(open: true), for: chat)
        try await until("no time limit") {
            let row = session.summary(of: chat.id, on: .mac)
            return row?.fullAccessOpen == true && row?.fullAccessEndsMs == nil
        }
        await session.endFullAccess(for: chat)
        try await until("the mode before") {
            session.summary(of: chat.id, on: .mac)?.mode == .ask
        }

        await session.setMode(.mode(.auto), for: chat)
        try await until("Auto and its sandbox state") {
            session.summary(of: chat.id, on: .mac)?.sandboxed == true
                && session.projectMode(in: nil, on: .mac) == .auto
        }
        XCTAssertNil(session.lastError)
    }

    func testTheWindowOpensWithContent() {
        XCTAssertTrue(session.projects.hasLoaded)
        XCTAssertTrue(session.approvals.hasLoaded)
        XCTAssertEqual(session.activity.state.total, 0)
    }

    func testApprovalRoundTripShowsTheEntryLive() async throws {
        session.createProject(named: "Garden")
        try await until("the project") { session.projects.rows.count == 2 }

        // General comes first.
        session.runDemo(.writeNote, project: session.projects.rows[1])
        _ = NSApplication.shared
        try await until("the card") { session.approvals.rows.count == 1 }
        try await until("the number on the icon") { NSApplication.shared.dockTile.badgeLabel == "1" }
        let card = session.allApprovals[0]
        XCTAssertEqual(card.card.projectName, "Garden")
        XCTAssertEqual(card.place, .mac)
        XCTAssertEqual(session.activity.state.total, 0, "nothing runs before the answer")

        session.approve(card, forProject: false)
        try await until("the card to leave") { session.approvals.rows.isEmpty }
        try await until("the number to leave the icon") { NSApplication.shared.dockTile.badgeLabel == nil }
        try await until("the entry") { session.activity.state.total == 1 }
        let entry = session.activity.window.rows[0]
        XCTAssertEqual(entry.outcome, .succeeded)
        XCTAssertEqual(entry.outcomeText, "Ran after you allowed it once")
        XCTAssertNil(session.lastError)
    }

    func testAnsweringTwiceShowsAMessageNotACrash() async throws {
        session.runDemo(.writeNote)
        try await until("the card") { session.approvals.rows.count == 1 }
        let card = session.allApprovals[0]
        session.deny(card)
        try await until("the card to leave") { session.approvals.rows.isEmpty }
        session.approve(card, forProject: false)
        try await until("the error") { session.lastError != nil }
        XCTAssertEqual(session.lastError, "This was already answered.")
    }

    func testSettingsOpenInTheMainWindowAndKeepTheDraft() {
        session.draft.text = "Half a message"
        session.select(.settings)
        XCTAssertEqual(session.selection, .settings)
        XCTAssertNil(session.openChat)
        session.select(.newChat(project: nil))
        XCTAssertEqual(session.draft.text, "Half a message")
    }

    func testActivityClearWaitsForSettingsApprovalAcrossTheBridge() async throws {
        var requestedCard: String?
        let listener = ClearActivityProbe { cardId, summary in
            requestedCard = cardId
            XCTAssertTrue(summary.contains("30 days"))
        }
        let session = try XCTUnwrap(self.session)
        let clear = Task { try await session.clearActivity(days: 30, listener: listener) }
        try await until("the retention approval") {
            requestedCard != nil && session.approvals.rows.first?.id == requestedCard
        }
        XCTAssertEqual(session.activity.state.total, 0)
        let card = try XCTUnwrap(requestedCard)
        try await session.core.approve(cardId: card, forProject: false)
        let removed = try await clear.value
        XCTAssertEqual(removed, 0)
        XCTAssertEqual(session.activityRetentionRevision, 1)
        try await until("the audit entry") {
            session.activity.window.rows.first?.summary == "Cleared 0 entries older than 30 days"
        }
    }

    /// A pressed notification opens its chat as soon as it is known.
    func testANotificationOpensItsChat() async throws {
        try await until("General") { session.generalProjectId != nil }
        _ = await session.startChat(in: nil, agent: .codex, text: "Plan the garden")
        let chat = try XCTUnwrap(session.openChat).id
        session.select(.activity)
        session.open(notice: .chat("c", on: .device("not here yet")))
        XCTAssertEqual(session.selection, .activity, "its device may still connect")
        try await until("the chat's row") { session.summary(of: chat, on: .mac) != nil }
        session.open(notice: .chat(chat, on: .mac))
        XCTAssertEqual(session.selection, .chat(chat, on: .mac))
        session.open(notice: .chat("deleted", on: .mac))
        XCTAssertEqual(session.selection, .chat(chat, on: .mac), "a chat that is gone opens nothing")
        XCTAssertNil(session.opening)
        session.open(notice: .devices)
        XCTAssertEqual(session.selection, .devices)
        // The user went on meanwhile: it no longer takes them away.
        session.open(notice: .chat("c", on: .device("not here yet")))
        session.select(.activity)
        XCTAssertNil(session.opening)
    }

    func testAHundredThousandEntries() async throws {
        session.seedDemo(entries: 100_000)
        try await until("100,000 entries", timeout: .seconds(120)) {
            session.activity.state.total == 100_000
        }
        let list = session.activity
        // Only the tail crossed to the app.
        XCTAssertEqual(list.window.rows.count, Int(ActivityListController.tailRows))
        XCTAssertEqual(list.window.rows.last?.seq, 100_000)
        XCTAssertTrue(list.state.isFollowing)

        // Search finds an old entry; revealing it loads only its neighbourhood.
        let found = await session.search("Inbox 123")
        let results = try XCTUnwrap(found)
        XCTAssertGreaterThan(results.total, 0)
        let hit = try XCTUnwrap(results.hits.last)
        let before = session.core.metrics()
        list.reveal(hit.seq)
        try await until("the hit") { list.window.index(of: hit.seq) != nil }
        let read = session.core.metrics().rowsRead - before.rowsRead
        XCTAssertLessThanOrEqual(read, UInt64(ActivityListController.span) + 1)
        XCTAssertFalse(list.state.isFollowing)

        // Resizing with 100,000 entries costs the same as with ten.
        let clock = ContinuousClock()
        let start = clock.now
        for height in stride(from: 300.0, through: 900.0, by: 10.0) {
            window.setContentSize(NSSize(width: 700, height: height))
            window.contentView?.layoutSubtreeIfNeeded()
        }
        let perResize = (clock.now - start) / 61
        XCTAssertLessThan(perResize, .milliseconds(8), "a resize must fit in a frame")

        list.jumpToLatest()
        try await until("the tail") { list.window.rows.last?.seq == 100_000 }
    }
}

private final class ClearActivityProbe: ActivityClearListener {
    let received: @MainActor @Sendable (String, String) -> Void

    init(received: @escaping @MainActor @Sendable (String, String) -> Void) {
        self.received = received
    }

    func confirm(cardId: String, summary: String) {
        Task { @MainActor in received(cardId, summary) }
    }
}
