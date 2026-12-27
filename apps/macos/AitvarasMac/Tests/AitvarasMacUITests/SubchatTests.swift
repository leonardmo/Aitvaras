import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class SubchatTests: XCTestCase {
    private func subchat(
        _ id: String, _ state: ChatState, urgency: UInt32, on place: Place = .mac, away: String? = nil,
        cards: [TranscriptRow] = [], proposals: [ProposalView] = []
    ) -> PlacedSubchat {
        PlacedSubchat(
            place: place,
            row: SubchatRow(
                chat: GallerySample.chat(id, id, "bug", state, parent: "a").chat, step: "Run 12 of 20", urgency: urgency,
                sinceMs: nil, cards: cards, approvals: [], proposals: proposals),
            away: away)
    }

    func testDevicesMixByUrgencyAndAMovedSubchatShowsOnce() {
        let rows = Subchats.merged([
            subchat("b1", .running, urgency: 3, on: .device("old"), away: "Laptop is offline"),
            subchat("b2", .needsYou, urgency: 0, on: .device("server")),
            subchat("b1", .running, urgency: 3),
            subchat("b0", .running, urgency: 3, on: .device("server")),
        ])
        XCTAssertEqual(rows.map(\.id), ["b2", "b0", "b1"])
        XCTAssertEqual(rows.last?.place, .mac)
    }

    func testADeviceThatIsAwayKeepsTheLastStep() {
        XCTAssertEqual(
            subchat("b", .running, urgency: 3, away: "Home server is offline").step, "Run 12 of 20, Home server is offline")
    }

    func testStopAllNamesTheDevicesItMissed() {
        XCTAssertNil(AppSession.notStopped([]))
        XCTAssertEqual(
            AppSession.notStopped(["Home server", "Laptop"]),
            "Couldn't reach Home server and Laptop. Subchats there may still run.")
    }

    func testOnlyWhatWaitsInASubchatShowsInItsParent() {
        func question(_ seq: UInt64, waits: Bool) -> TranscriptRow {
            TranscriptRow(
                seq: seq, item: .questions(request: "q", questions: [], answered: !waits, actionable: waits), grouped: false,
                activity: nil, details: false)
        }
        func proposal(_ status: String) -> ProposalView {
            ProposalView(id: status, revision: 1, status: status, mayRepeat: false, changes: [], fields: [], servers: [])
        }
        let on = ProposalServerView(
            id: "s", name: "s", status: "enabled", tools: [], hosted: false, needsSignIn: false, keys: [], otherKeys: [],
            hasKey: false, problem: nil)
        var done = proposal("approved")
        done.servers = [on]
        let cards = SubchatCard.waiting(in: [
            subchat(
                "b", .needsYou, urgency: 0, cards: [question(1, waits: true), question(2, waits: false)],
                proposals: [proposal("pending"), done])
        ])
        XCTAssertEqual(cards.map(\.id), ["b row 1", "b proposal pending 1"])
    }

    func testACardInTheParentAnswersTheSubchatsRequest() throws {
        var allowed: [String] = []
        var actions = TranscriptActions()
        actions.approve = { card, project in allowed.append("\(card) \(project)") }
        let item = TranscriptItem.approval(
            request: "r", cardId: "c", tool: "Bash", summary: "", detail: #"{"command":"ls"}"#, warnings: [],
            canAllowForProject: false, answered: false, actionable: true, reviewing: nil, blocked: nil, unreviewed: nil)
        let card = try XCTUnwrap(TranscriptLayouts.card(item, actions: actions, inputs: CardInputs(), count: { "1 of 2" }))
        XCTAssertEqual(card.count?(), "1 of 2")
        XCTAssertNil(card.toggleAll)
        card.buttons.last?.action()
        XCTAssertEqual(allowed, ["c false"])
        let answered = TranscriptItem.plan(request: "p", plan: parseMarkdown(text: "x"), answered: true, actionable: false)
        XCTAssertNil(TranscriptLayouts.card(answered, actions: actions, inputs: CardInputs(), count: { nil }))
    }

    func testTheCardSaysWhoseItIs() {
        let source = CardSource(glyph: "bug", title: "Check the migration")
        XCTAssertEqual(
            CardSource.label(waits: true, from: source, "Plan"), "Needs you, from the subchat Check the migration: Plan")
        XCTAssertEqual(CardSource.label(waits: true, from: nil, "Plan"), "Needs you: Plan")
    }

    func testANoteAboutASubchatOpensIt() throws {
        var opened: [String] = []
        var actions = TranscriptActions()
        actions.openChat = { opened.append($0) }
        func buttons(_ subchat: String?) -> [String] {
            let layout = TranscriptLayouts.layout(
                .conversation(
                    id: "m", summary: "Check the migration finished", detail: "Done", cancellable: false, subchat: subchat),
                actions: actions)
            guard case .line(let line)? = layout.parts.first else { return [] }
            line.second?.action()
            return [line.button, line.second].compactMap { $0?.title }
        }
        XCTAssertEqual(buttons(nil), ["Show"])
        XCTAssertEqual(buttons("b"), ["Show", "Open"])
        XCTAssertEqual(opened, ["b"])
    }

    // MARK: Starting

    func testAnotherDeviceKeepsTheModelWhereItHasIt() {
        func choice(_ device: String, _ agent: ChatAgent, _ model: String, _ effort: String) -> WorkerChoice {
            WorkerChoice(device: device, name: device, agent: agent, model: model, effort: effort, worktrees: false, online: true)
        }
        let picks = StartPicks(choices: [
            choice("a", .claudeCode, "big", "low"), choice("a", .claudeCode, "big", "high"), choice("a", .codex, "c", "low"),
            choice("b", .codex, "c", "low"), choice("b", .claudeCode, "small", "low"),
            choice("b", .claudeCode, "big", "high"), choice("c", .codex, "c", "high"),
        ])
        XCTAssertEqual(picks.devices(), [0, 3, 6])
        XCTAssertEqual(picks.models(on: "a"), [0, 2])
        XCTAssertEqual(picks.efforts(like: picks.choices[0]), [0, 1])
        XCTAssertEqual(picks.move(1, to: "b"), 5)
        XCTAssertEqual(picks.move(0, to: "b"), 5, "the model with another effort")
        XCTAssertEqual(picks.move(2, to: "c"), 6)
        XCTAssertEqual(picks.move(0, to: "c"), 6, "whatever that device has")
        XCTAssertEqual(picks.move(0, to: "gone"), 0)
        XCTAssertEqual(picks.move(99, to: "b"), 0)
    }

    /// While a chat moves, both devices list it.
    func testAParentOnTwoDevicesShowsItsSubchatsOnce() {
        func row(_ id: String, on place: Place, parent: String? = nil) -> PlacedChat {
            PlacedChat(place: place, chat: GallerySample.chat(id, id, "bug", .seen, parent: parent).chat)
        }
        let nodes = ChatNode.tree([
            row("a", on: .device("server")), row("a", on: .mac), row("b", on: .mac, parent: "a"),
            row("c", on: .device("laptop"), parent: "a"),
        ])
        XCTAssertEqual(nodes.map(\.chat.place), [.device("server"), .mac])
        XCTAssertEqual(nodes.map { $0.subchats.map(\.chat.id) }, [["c"], ["b"]])
    }

    func testANewSubchatStartsAsItsParentButNeverInFullAccess() {
        var parent = GallerySample.chat("a", "a", "bug", .seen).chat
        parent.agent = .codex
        parent.model = "m"
        parent.effort = "high"
        XCTAssertEqual(
            AppSession.subchatChoice(of: parent), ModelChoice(agent: .codex, model: "m", effort: "high", account: nil))
        for (mode, agent, expected) in [
            (ChatMode.ask, ChatAgent.codex, ChatMode.ask), (.auto, .codex, .auto), (.fullAccess, .codex, .auto),
            (.fullAccess, .pi, .ask),
        ] {
            parent.mode = mode
            XCTAssertEqual(AppSession.subchatMode(of: parent, agent: agent), expected)
        }
        // Picked, and the parent was lowered since.
        for (mode, picked, expected) in [
            (ChatMode.auto, ChatMode.auto, ChatMode.auto), (.ask, .auto, .ask), (.fullAccess, .ask, .ask),
            (.fullAccess, .auto, .auto), (.fullAccess, .fullAccess, .auto),
        ] {
            parent.mode = mode
            XCTAssertEqual(AppSession.subchatMode(of: parent, agent: .codex, picked: picked), expected)
        }
    }

    func testModesAboveTheParentsAreGreyWithTheReason() {
        var chat = GallerySample.chat("b", "b", "bug", .seen, parent: "a").chat
        chat.mode = .ask
        chat.modeLimit = .ask
        func options() -> [PickerOption] {
            ModePanel(state: ModeState(chat: chat, minutes: 60), minutes: nil, pick: { _ in }, end: {}, close: {}).options
        }
        XCTAssertEqual(options().map(\.enabled), [true, false, false])
        XCTAssertEqual(options().map(\.note), [nil, "The parent chat is in Ask", "The parent chat is in Ask"])
        chat.modeLimit = nil
        XCTAssertEqual(options().map(\.enabled), [true, true, true])
    }

    // MARK: Folding

    func testFoldedChatsAreKeptOnThisMac() throws {
        let suite = "subchat-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let folded = FoldedChats("k", defaults: defaults)
        folded.toggle("a")
        XCTAssertTrue(FoldedChats("k", defaults: defaults).contains("a"))
        folded.toggle("a")
        XCTAssertFalse(FoldedChats("k", defaults: defaults).contains("a"))
        for n in 0..<(FoldedChats.kept + 5) { folded.toggle("c\(n)") }
        XCTAssertEqual(folded.ids.count, FoldedChats.kept)
        XCTAssertFalse(folded.contains("c0"))
    }

    func testAFoldedParentIgnoresASubchatOnADeviceThatIsAway() {
        let node = ChatNode(
            chat: GallerySample.chat("a", "a", "bug", .seen),
            subchats: [GallerySample.chat("b", "b", "bug", .needsYou, parent: "a")])
        XCTAssertEqual(node.status()?.text, "Subchat needs you: b")
        XCTAssertNil(node.status(away: [node.subchats[0].id]))
    }
}
