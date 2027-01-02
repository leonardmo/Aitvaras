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
        func picked(_ agent: ChatAgent, _ model: String, _ effort: String) -> ModelChoice {
            ModelChoice(agent: agent, model: model, effort: effort)
        }
        XCTAssertEqual(picks.index(of: picked(.claudeCode, "big", "high"), on: "a"), 1)
        XCTAssertEqual(picks.index(of: picked(.claudeCode, "big", "max"), on: "a"), 0, "an effort that isn't offered")
        XCTAssertNil(picks.index(of: picked(.claudeCode, "small", "low"), on: "a"), "only the other device has it")
        XCTAssertEqual(picks.move(1, to: "b"), 5)
        XCTAssertEqual(picks.move(0, to: "b"), 5, "the model with another effort")
        XCTAssertEqual(picks.move(2, to: "c"), 6)
        XCTAssertEqual(picks.move(0, to: "c"), 6, "whatever that device has")
        XCTAssertEqual(picks.move(0, to: "gone"), 0)
        XCTAssertEqual(picks.move(99, to: "b"), 0)
    }

    /// The card's picker is the composer's, and offers only what can run.
    func testTheCardsPickerOffersOnlyWhatCanRun() throws {
        func choice(_ agent: ChatAgent, _ model: String, _ effort: String) -> WorkerChoice {
            WorkerChoice(device: "a", name: "a", agent: agent, model: model, effort: effort, worktrees: false, online: true)
        }
        func model(_ id: String, _ name: String) -> ChatModel {
            ChatModel(
                id: id, name: name, description: "", efforts: ["low", "high", "max"], defaultEffort: "high", isDefault: false,
                more: false)
        }
        let known = StartOffer(
            accounts: ["claude", "claude@work"].map {
                AgentAccount(
                    id: $0, agent: .claudeCode, title: $0, name: "", state: .signedIn, problem: nil, version: nil,
                    models: [model("opus-5-6", "Opus 5.6"), model("opus-5", "Opus 5")], modelsProblem: nil)
            },
            models: [.codex: [model("c", "Codex model")]], local: LocalModels(servers: []))
        let offer = known.limited(to: [
            choice(.claudeCode, "opus-5-6", "low"), choice(.claudeCode, "opus-5-6", "high"), choice(.claudeCode, "new", "low"),
        ])
        XCTAssertEqual(offer.agents, [.claudeCode], "no agent and no local model that can't run")
        XCTAssertNil(offer.local)
        XCTAssertEqual(offer.accounts.map(\.id), ["claude"], "the account it runs on")
        let models = try XCTUnwrap(offer.accounts.first?.models)
        XCTAssertEqual(models.map(\.name), ["Opus 5.6", "new"], "one this Mac doesn't know goes by its id")
        XCTAssertEqual(models.map(\.efforts), [["low", "high"], ["low"]])
        // A sensitive chat: only its local models.
        let local = known.limited(to: [choice(.pi, "home/qwen", "")])
        XCTAssertEqual(local.agents, [])
        XCTAssertNotNil(local.local)
    }

    /// Each account has its own row and models, and a pick stays on it (D47).
    func testTheCardsPickerHasARowPerAccount() throws {
        func choice(_ account: String?, _ name: String?, _ model: String, _ effort: String = "low") -> WorkerChoice {
            WorkerChoice(
                device: "a", name: "a", agent: .claudeCode, model: model, effort: effort, worktrees: false, online: true,
                account: account, accountName: name)
        }
        func account(_ id: String, _ title: String) -> AgentAccount {
            AgentAccount(
                id: id, agent: .claudeCode, title: title, name: "", state: .signedIn, problem: nil, version: nil, models: [],
                modelsProblem: nil)
        }
        // The parent's account comes first; this Mac doesn't know the last one.
        let choices = [
            choice("claude@work", "Work", "big"), choice("claude@work", "Work", "big", "high"),
            choice("claude", "Main account", "big"), choice("claude", "Main account", "small"),
            choice("claude@new", "New", "big"),
        ]
        let known = StartOffer(accounts: [account("claude", "Claude Code"), account("claude@work", "Claude Code (Work)")])
        let offer = known.limited(to: choices)
        let rows = AgentOption.all(offer.agents, accounts: offer.accounts, models: offer.models)
        XCTAssertEqual(rows.map(\.id), ["claude@work", "claude", "claude@new"])
        XCTAssertEqual(rows.map(\.title), ["Claude Code (Work)", "Claude Code", "Claude Code (New)"])
        XCTAssertEqual(rows.map { $0.models.map(\.id) }, [["big"], ["big", "small"], ["big"]])

        let picks = StartPicks(choices: choices)
        func index(_ account: String?, _ model: String, _ effort: String = "low") -> Int? {
            picks.index(of: ModelChoice(agent: .claudeCode, model: model, effort: effort, account: account), on: "a")
        }
        XCTAssertEqual(index("claude@work", "big", "high"), 1)
        XCTAssertEqual(index(nil, "big", "high"), 2, "the main account, with an effort it has")
        XCTAssertEqual(index("claude@new", "big"), 4)
        XCTAssertNil(index("claude@work", "small"), "only the main account has it")

        XCTAssertEqual(offer.models(of: choices[3]).map(\.id), ["big", "small"], "a decided card names its account's model")

        // Another device: the account of the same name, else its first one.
        var private_ = choice("claude@p", "Private", "big")
        var there = [choice("claude", "Work", "big"), choice("claude@q", "private", "big")]
        for at in there.indices { there[at].device = "b" }
        XCTAssertEqual(StartPicks(choices: [private_] + there).move(0, to: "b"), 2)
        private_.accountName = "Team"
        XCTAssertEqual(StartPicks(choices: [private_] + there).move(0, to: "b"), 1)

        // An older device names no account: it takes its first one.
        let old = [choice(nil, nil, "big")]
        XCTAssertEqual(known.limited(to: old).accounts.map(\.id), ["claude"])
        XCTAssertEqual(known.account(of: old[0]), "claude")
        XCTAssertEqual(StartPicks(choices: old).index(of: ModelChoice(agent: .claudeCode, model: "big", effort: "low"), on: "a"), 0)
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
        // The way out of Full access is the first thing in its panel.
        var ended = 0
        let full = ModePanel(
            state: ModeState(mode: .fullAccess, open: true), minutes: nil, pick: { _ in }, end: { ended += 1 }, close: {}
        ).options
        XCTAssertEqual(full.map(\.title).first, "End Full access")
        full.first?.action()
        XCTAssertEqual(ended, 1)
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
