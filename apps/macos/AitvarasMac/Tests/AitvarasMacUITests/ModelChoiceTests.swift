import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// What the Model chip offers (#282): models from the CLI's list, effort
/// that follows the model, and a retired model that holds Send.
final class ModelChoiceTests: XCTestCase {
    private func model(_ id: String, default isDefault: Bool = false, efforts: [String] = []) -> ChatModel {
        ChatModel(
            id: id, name: id.uppercased(), description: "", efforts: efforts, defaultEffort: efforts.first,
            isDefault: isDefault, more: false)
    }

    private var list: [ChatModel] {
        [model("big", default: true, efforts: ["low", "high"]), model("small")]
    }

    /// The default's account isn't on the device: the same agent there, not
    /// whatever is listed first.
    func testAMissingAccountFallsBackToTheSameAgent() {
        let options = [
            AgentOption(agent: .codex, title: "Codex", models: []),
            AgentOption(agent: .claudeCode, account: "claude:home", title: "Home", models: []),
            AgentOption(agent: .claudeCode, account: "claude:lab", title: "Lab", models: []),
        ]
        func start(_ agent: ChatAgent, _ account: String?, in options: [AgentOption]) -> String? {
            AgentOption.start(agent, account: account, in: options)?.id
        }
        XCTAssertEqual(start(.claudeCode, "claude:lab", in: options), "claude:lab")
        XCTAssertEqual(start(.claudeCode, "claude:work", in: options), "claude:home")
        XCTAssertEqual(start(.claudeCode, nil, in: options), "claude:home")
        XCTAssertEqual(start(.claudeCode, "claude:work", in: [options[0]]), "codex")
        XCTAssertNil(start(.claudeCode, nil, in: []))
    }

    func testANewChatPinsTheDefaultModel() {
        let choice = ModelChoice.pinned(agent: .claudeCode, model: "", effort: "", in: list)
        XCTAssertEqual(choice, ModelChoice(agent: .claudeCode, model: "big", effort: "low"))
        XCTAssertEqual(choice.title(in: list), "Claude, BIG, Low")
    }

    /// M2: a chat that never picked an effort shows the model's default;
    /// a model without effort levels shows none.
    func testTheDefaultEffortIsShown() {
        let open = ModelChoice(agent: .claudeCode, model: "big", effort: "")
        XCTAssertEqual(open.shownEffort(in: list), "low")
        XCTAssertEqual(open.title(in: list), "Claude, BIG, Low")
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: "big", effort: "high").shownEffort(in: list), "high")
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: "small", effort: "").shownEffort(in: list), "")
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: "small", effort: "").title(in: list), "Claude, SMALL")
    }

    /// DS8: the Mode chip's minutes, rounded up, never negative.
    func testModeStateSaysHowFullAccessEnds() {
        let now = Date(timeIntervalSince1970: 1_000)
        let limited = ModeState(mode: .fullAccess, endsMs: 1_000_000 + 42 * 60_000)
        XCTAssertEqual(limited.minutesLeft(at: now), 42)
        XCTAssertNil(ModeState(mode: .fullAccess, open: true).minutesLeft(at: now))
        XCTAssertNil(ModeState(mode: .ask, endsMs: 1_000_000).minutesLeft(at: now))
        XCTAssertEqual(ModeState(mode: .auto, minutes: 60).length, "For an hour")
        XCTAssertEqual(ModeState(mode: .auto, minutes: 15).length, "For 15 minutes")
        XCTAssertEqual(ModeState(mode: .auto, minutes: 240).length, "For 4 hours")
    }

    func testModeStateSaysWhatTheRunningTurnDoes() {
        XCTAssertNil(ModeState(mode: .fullAccess).turnNote)
        XCTAssertTrue(ModeState(mode: .fullAccess, turnStays: true).turnNote!.contains("stays in the sandbox"))
        XCTAssertTrue(ModeState(mode: .ask, turnStays: false).turnNote!.contains("asks about everything"))
    }

    /// The warnings of a chat on a local model (local-models.md): a line at
    /// Auto and Full access, none at Ask and none with another agent.
    @MainActor func testTheModePanelWarnsOnALocalModel() {
        func notes(_ state: ModeState) -> [String?] { panel(state).options.map(\.note) }
        XCTAssertEqual(notes(ModeState(mode: .fullAccess)), [nil, nil, nil, nil], "the first is its end")
        let inside = notes(ModeState(mode: .auto, local: true))
        XCTAssertNil(inside[0])
        XCTAssertTrue(inside[1]!.hasPrefix("Asks more here"))
        XCTAssertTrue(inside[2]!.hasPrefix("Only the sandbox limits it."))
        let outside = notes(ModeState(mode: .fullAccess, local: true, sandbox: SandboxChoice(outside: true)))
        XCTAssertTrue(outside[3]!.hasPrefix("No sandbox limits it."))
    }

    /// Full access on a local model asks first and changes nothing itself;
    /// with another agent the lengths are in the panel.
    @MainActor func testFullAccessOnALocalModelAsksFirst() {
        var asked: [LocalModelWarnings.Question] = []
        var picked = 0
        func choose(_ state: ModeState, _ title: String) {
            panel(state, pick: { _ in picked += 1 }, ask: { asked.append($0) })
                .options.first { $0.title == title }!.action()
        }
        choose(ModeState(mode: .ask, local: true), "Full access")
        XCTAssertEqual(asked, [.fullAccess])
        choose(ModeState(mode: .ask), "Full access")
        XCTAssertEqual(asked, [.fullAccess])
        XCTAssertEqual(picked, 0)
        choose(ModeState(mode: .ask, local: true), "Auto")
        XCTAssertEqual(picked, 1)
    }

    /// What the menu says comes from the chat's row, also where it offers no
    /// choice: another agent's turn while a switch waits.
    func testTheRowSaysWhereFullAccessRuns() {
        func state(
            _ sandboxed: Bool, next: Bool? = nil, mayLeave: Bool = true, mode: ChatMode = .fullAccess,
            _ state: ChatState = .seen, agent: ChatAgent = .pi
        ) -> ModeState {
            var row = ChatSummary(
                id: "c", projectId: "p", title: "Chat", glyph: "chat", archived: false, agentTitle: "", state: state,
                unseen: false, updatedMs: 1, mode: mode, sandboxed: sandboxed, continuedFrom: nil, continuedAs: [],
                worktree: nil)
            (row.agent, row.sandboxNext, row.mayLeaveSandbox) = (agent, next, mayLeave)
            return ModeState(chat: row, minutes: 60)
        }
        XCTAssertEqual(state(true).sandbox, SandboxChoice(outside: false))
        XCTAssertFalse(state(true).outside)
        XCTAssertEqual(state(false).sandbox, SandboxChoice(outside: true))
        XCTAssertTrue(state(false).outside)
        XCTAssertEqual(state(false, .running).sandbox, SandboxChoice(outside: true, turnRuns: true))
        XCTAssertEqual(state(true, .needsYou).sandbox, SandboxChoice(outside: false, turnRuns: true))
        let switching = state(false, mayLeave: false, .running)
        XCTAssertNil(switching.sandbox)
        XCTAssertTrue(switching.outside)
        XCTAssertFalse(state(true, next: false, mayLeave: false, .running).outside)
        XCTAssertFalse(state(false, next: true, .running).outside)
        XCTAssertTrue(state(true, next: false, .running).outside)
        XCTAssertFalse(state(false, next: true, mayLeave: false, mode: .ask, .running).outside)
        XCTAssertTrue(state(true).local)
        XCTAssertFalse(state(true, agent: .claudeCode).local)
    }

    /// Leaving asks, coming back doesn't, and during a turn neither goes.
    @MainActor func testTheSandboxIsAChoiceOfItsOwn() {
        var asked: [LocalModelWarnings.Question] = []
        var entered = 0
        func last(_ choice: SandboxChoice?) -> PickerOption {
            panel(
                ModeState(mode: .fullAccess, local: true, sandbox: choice), ask: { asked.append($0) },
                enter: { entered += 1 }).options.last!
        }
        XCTAssertEqual(last(nil).title, "Full access")
        let leave = last(SandboxChoice(outside: false))
        XCTAssertTrue(leave.enabled && leave.risk)
        leave.action()
        XCTAssertEqual(asked, [.leaveSandbox])
        let back = last(SandboxChoice(outside: true))
        XCTAssertEqual(back.title, "Back into the sandbox")
        back.action()
        XCTAssertEqual(asked.count, 1)
        XCTAssertEqual(entered, 1)
        for outside in [true, false] {
            let waits = last(SandboxChoice(outside: outside, turnRuns: true))
            XCTAssertFalse(waits.enabled)
            XCTAssertEqual(waits.detail, "Once this turn has ended")
        }
    }

    func testTheQuestionsSayWhatCanHappen() {
        let full = LocalModelWarnings.Question.fullAccess.message(device: "this Mac")
        XCTAssertTrue(full.contains(LocalModelWarnings.first) && full.hasSuffix("The sandbox stays on."))
        let leave = LocalModelWarnings.Question.leaveSandbox.message(device: "Home server")
        XCTAssertTrue(leave.contains("on Home server") && leave.contains("send it anywhere, without asking"))
        XCTAssertEqual(ModeState(mode: .ask).lengthTitle, "For an Hour")
        XCTAssertEqual(ModeState(mode: .ask, minutes: 240).lengthTitle, "For 4 Hours")
        XCTAssertEqual(ModeState(mode: .ask, minutes: 15).lengthTitle, "For 15 Minutes")
    }

    @MainActor private func panel(
        _ state: ModeState, pick: @escaping (ModeChoice) -> Void = { _ in },
        ask: @escaping (LocalModelWarnings.Question) -> Void = { _ in }, enter: @escaping () -> Void = {}
    ) -> ModePanel {
        ModePanel(state: state, minutes: nil, pick: pick, end: {}, ask: ask, enterSandbox: enter, close: {})
    }

    func testFullAccessMinutesLeft() {
        let now = Date(timeIntervalSince1970: 1_000)
        XCTAssertEqual(FullAccessClock(endsMs: 1_000_000 + 60 * 60_000).minutes(at: now), 60)
        XCTAssertEqual(FullAccessClock(endsMs: 1_000_000 + 61_000).minutes(at: now), 2)
        XCTAssertEqual(FullAccessClock(endsMs: 1_000_000).minutes(at: now), 0)
        XCTAssertEqual(FullAccessClock(endsMs: 0).minutes(at: now), 0)
    }

    func testARememberedModelThatIsGoneFallsBackToTheDefault() {
        let choice = ModelChoice.pinned(agent: .codex, model: "gone", effort: "high", in: list)
        XCTAssertEqual(choice, ModelChoice(agent: .codex, model: "big", effort: "high"))
    }

    func testEffortFollowsTheModel() {
        let start = ModelChoice(agent: .claudeCode, model: "big", effort: "high")
        XCTAssertEqual(start.with(model: list[1]).effort, "", "small has no effort levels")
        XCTAssertEqual(
            ModelChoice(agent: .claudeCode, model: "small", effort: "").with(model: list[0]).effort, "low",
            "the model's default where the old effort doesn't fit")
        XCTAssertEqual(start.with(model: list[0]).effort, "high")
    }

    func testWithoutAListOnlyTheDefault() {
        let choice = ModelChoice.pinned(agent: .codex, model: "gpt-x", effort: "high", in: [])
        XCTAssertEqual(choice, ModelChoice(agent: .codex, model: "", effort: ""))
        XCTAssertEqual(choice.title(in: []), "Codex, Default model")
        XCTAssertEqual(choice.shown(in: []).name, "Codex", "the chip says who answers")
        XCTAssertFalse(choice.isRetired(in: []))
        XCTAssertNil(choice.sentModel, "the core takes the project's setting")
        XCTAssertNil(choice.sentEffort)
    }

    /// The same words as Android's `modelWords` (composer.md, "The Model chip
    /// says who answers").
    func testTheChipSaysWhoAnswers() {
        var preset = list[0]
        preset.isDefault = true
        preset.defaultEffort = "low"
        let models = [preset]
        let unnamed = ModelChoice(agent: .claudeCode, model: "", effort: "").shown(in: models)
        XCTAssertEqual(unnamed.name, preset.name)
        XCTAssertEqual(unnamed.effort, "low")
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: "", effort: "high").shown(in: models).effort, "high")
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: preset.id, effort: "").shown(in: models).name, preset.name)
        XCTAssertEqual(ModelChoice(agent: .claudeCode, model: "old-1", effort: "").shown(in: models).name, "old-1")
        XCTAssertEqual(ModelChoice(agent: .pi, model: "", effort: "").shown(in: []).name, "Local models")
    }

    /// Another device starts an unpicked chat with its own project choice,
    /// which this Mac doesn't know, so the chip names no model.
    func testAnUnpickedChatOnAnotherDeviceNamesNoModel() {
        let choice = ModelChoice.forNewChat(agent: .claudeCode, picked: nil, projectDefault: nil, here: false, in: list)
        XCTAssertEqual(choice.shown(in: list, leavesToDevice: true).name, "Claude Code")
        XCTAssertEqual(choice.title(in: list, unnamed: ModelChoice.deviceChoice), "Claude, Device's choice")
        XCTAssertNil(choice.sentModel)
        XCTAssertNil(choice.sentEffort)
        // "Device's choice" picked again, after a model.
        let unnamed = ModelChoice(agent: .claudeCode, model: "", effort: "")
        XCTAssertEqual(
            ModelChoice.forNewChat(agent: .claudeCode, picked: unnamed, projectDefault: nil, here: false, in: list), unnamed)
        // This Mac's project default isn't the other device's.
        let mine = ModelChoice(agent: .claudeCode, model: "small", effort: "")
        XCTAssertEqual(
            ModelChoice.forNewChat(agent: .claudeCode, picked: nil, projectDefault: mine, here: false, in: list), unnamed)
        XCTAssertEqual(
            ModelChoice.forNewChat(agent: .claudeCode, picked: nil, projectDefault: mine, here: true, in: list), mine)
    }

    func testAPickOnAnotherDeviceIsShownAndSent() {
        let big = ModelChoice(agent: .claudeCode, model: "big", effort: "high")
        let choice = ModelChoice.forNewChat(agent: .claudeCode, picked: big, projectDefault: nil, here: false, in: list)
        XCTAssertEqual(choice, big)
        XCTAssertEqual(choice.sentModel, "big")
        // A pick for the other agent doesn't count.
        XCTAssertNil(
            ModelChoice.forNewChat(agent: .codex, picked: big, projectDefault: nil, here: false, in: list).sentModel)
    }

    /// Only a device that can take another model now holds Send; an
    /// offline one replaces the model when the message reaches it.
    func testARetiredModelHoldsSendOnlyWhereItCanBeChanged() {
        let gone = ModelChoice(agent: .claudeCode, model: "old", effort: "")
        XCTAssertTrue(gone.holdsSend(in: list, reachable: true))
        XCTAssertFalse(gone.holdsSend(in: list, reachable: false))
        XCTAssertFalse(ModelChoice(agent: .claudeCode, model: "big", effort: "").holdsSend(in: list, reachable: true))
    }

    /// #637: a project's fixed model is kept as the name its CLI offers the
    /// newest of a kind under. The page finds its model, and a chat's id
    /// comes first.
    func testADefaultModelIsFoundByItsKind() {
        var newest = model("opus-6", efforts: ["low", "high"])
        newest.kind = "opus"
        let models = [newest, model("opus-5")]
        let fixed = ModelChoice(agent: .claudeCode, model: "opus", effort: "high")
        XCTAssertFalse(fixed.isRetired(in: models))
        XCTAssertEqual(models.holding("opus")?.id, "opus-6")
        XCTAssertEqual(models.holding("opus-5")?.id, "opus-5")
        XCTAssertNil(models.holding("sonnet"))
    }

    func testARetiredModel() {
        let choice = ModelChoice(agent: .claudeCode, model: "old", effort: "")
        XCTAssertTrue(choice.isRetired(in: list))
        XCTAssertFalse(ModelChoice(agent: .claudeCode, model: "big", effort: "").isRetired(in: list))
        XCTAssertFalse(ModelChoice(agent: .claudeCode, model: "", effort: "").isRetired(in: list))
    }

    // MARK: Local models (#511)

    private func row(
        _ models: [ServerModel], problem: String? = nil, checking: Bool = false, trust: ModelServerTrust? = .thisDevice
    ) -> ModelServerRow {
        ModelServerRow(
            id: Self.server, name: "Mine", address: "http://127.0.0.1:11434", checking: checking, problem: problem,
            kind: .ollama, trust: trust, confirmable: nil, models: models)
    }

    private func local(_ id: String, tokens: UInt64? = nil, running: Bool? = nil, unusable: String? = nil, note: String? = nil) -> ServerModel {
        ServerModel(
            id: id, contextTokens: tokens, maxContextTokens: 262_144, images: nil, tools: true, running: running,
            local: true, coding: .yes, choice: "\(Self.server)/\(id)", unusable: unusable, note: note)
    }

    private static let server = "00000000-0000-0000-0000-000000000001"

    /// A row ends in the context it runs with, never in its maximum.
    func testALocalModelsRowSaysHowItStands() {
        XCTAssertEqual(LocalModels.ending(local("a", tokens: 32_768, running: true)), "32k")
        XCTAssertEqual(LocalModels.ending(local("a", running: false)), "Not running")
        XCTAssertEqual(LocalModels.ending(local("a", running: true)), "")
        // Why it can't run a chat stands under its name; an older device
        // says only the few words.
        XCTAssertEqual(LocalModels.ending(local("a", running: false, unusable: "No tools")), "")
        XCTAssertEqual(LocalModels.note(local("a", running: false, unusable: "No tools")), "No tools")
        XCTAssertEqual(LocalModels.note(local("a", unusable: "No tools", note: "Can't use tools")), "Can't use tools")
        // Its size isn't known, and it can be picked.
        let unread = local("a", running: false, note: "Couldn't read its size. Load and check")
        XCTAssertEqual(LocalModels.ending(unread), "")
        XCTAssertEqual(LocalModels.note(unread), "Couldn't read its size. Load and check")
        XCTAssertTrue(LocalModels.any(in: [row([unread])]))
        XCTAssertNil(LocalModels.note(local("a")))
        XCTAssertEqual(LocalModels.note(row([], checking: true)), "Checking…")
        XCTAssertEqual(LocalModels.note(row([], problem: "Nothing answers.")), "Can't be reached")
        XCTAssertEqual(LocalModels.note(row([])), "No models")
        XCTAssertNil(LocalModels.note(row([local("a")])))
    }

    @MainActor func testAServersHintSaysWhatItCountsAs() {
        let models = [local("a"), local("b")]
        XCTAssertEqual(ModelServerRows.hint(row(models)), "Ollama, 2 models, http://127.0.0.1:11434")
        XCTAssertEqual(
            ModelServerRows.hint(row(models, trust: .confirmedElsewhere)),
            "Ollama, 2 models, http://127.0.0.1:11434. Counts as cloud in this network.")
        XCTAssertEqual(
            ModelServerRows.hint(row([], problem: "Nothing answers at this address.", trust: nil)),
            "Nothing answers at this address, http://127.0.0.1:11434")
    }

    /// The Web search row says what is missing before how it is set up.
    @MainActor func testTheWebSearchRowSaysWhyNothingIsSearched() {
        func hint(_ problem: String? = nil, address: String? = nil, webAccess: Bool = true) -> String {
            WebSearchRow.hint(WebSearchView(service: WebSearchService(
                kind: .brave, name: "Brave Search", address: address, problem: problem), webAccess: webAccess))
        }
        XCTAssertEqual(hint(), "With your key")
        XCTAssertEqual(hint(address: "http://127.0.0.1:8888"), "http://127.0.0.1:8888")
        XCTAssertEqual(hint(webAccess: false), "Web access is off, so nothing is searched.")
        XCTAssertEqual(hint("The key is missing.", webAccess: false), "The key is missing.")
        XCTAssertTrue(WebSearchRow.hint(WebSearchView(service: nil, webAccess: true)).contains("Opening pages works"))
        XCTAssertEqual(TranscriptLayouts.symbol(tool: "mcp__aitvaras__aitvaras_web_search"), "globe")
    }

    /// The chip follows the server: away is not gone.
    func testAChatsLocalModelFollowsItsServer() {
        let choice = "\(Self.server)/small:4b"
        let models = LocalModels(servers: [row([local("small:4b", tokens: 32_768, running: true)])])
        XCTAssertEqual(models.model(choice).state, .ready)
        XCTAssertEqual(models.model(choice).name, "small:4b")
        XCTAssertEqual(LocalModels(servers: nil).model(choice).state, .checking)
        XCTAssertEqual(LocalModels(servers: [row([], problem: "Down")]).model(choice).state, .unreachable)
        XCTAssertEqual(LocalModels(servers: [row([local("other")])]).model(choice).state, .gone)
        XCTAssertEqual(LocalModels(servers: []).model(choice).state, .gone)
        XCTAssertFalse(LocalModels.any(in: [row([local("a", unusable: "No tools")])]))
        XCTAssertTrue(LocalModels.any(in: [row([local("a")])]))
        let pi = BundledPi(version: "1", found: true)
        XCTAssertTrue(LocalModels.only(accounts: [], pi: pi))
        XCTAssertFalse(LocalModels.only(accounts: nil, pi: pi), "not known yet")
        XCTAssertFalse(LocalModels.only(accounts: [], pi: BundledPi(version: "1", found: false)))
        // This Mac's default is no reason to fail on a device without local models.
        let work = AgentAccount(
            id: "claude", agent: .claudeCode, title: "Claude Code", name: "", state: .signedIn, problem: nil,
            version: nil, models: [], modelsProblem: nil)
        func runs(
            _ agent: ChatAgent, elsewhere: Bool = true, accounts: [AgentAccount]? = [work],
            found: Bool = true, servers: [ModelServerRow]? = []
        ) -> Bool {
            LocalModels.runs(
                agent, elsewhere: elsewhere, accounts: accounts,
                pi: BundledPi(version: "1", found: found), servers: servers)
        }
        XCTAssertFalse(runs(.pi))
        XCTAssertFalse(runs(.pi, found: false))
        XCTAssertTrue(runs(.pi, elsewhere: false))
        XCTAssertTrue(runs(.pi, servers: [row([], problem: "Down")]))
        XCTAssertTrue(runs(.claudeCode, accounts: []), "nobody set Claude up")
        XCTAssertFalse(runs(.claudeCode, servers: [row([local("a")])]))
        // A new chat is held back only once it's sure that none can run it.
        XCTAssertTrue(LocalModels.mayRun(on: nil))
        XCTAssertTrue(LocalModels.mayRun(on: [row([local("a")])]))
        XCTAssertTrue(LocalModels.mayRun(on: [row([], problem: "Down")]))
        XCTAssertFalse(LocalModels.mayRun(on: []))
        XCTAssertFalse(LocalModels.mayRun(on: [row([]), row([local("a", unusable: "No tools")])]))
    }

    func testAStoredAgentIsRead() {
        XCTAssertEqual([ChatAgent(kind: "pi"), ChatAgent(kind: "codex"), ChatAgent(kind: "new")], [.pi, .codex, .claudeCode])
    }

    /// Only what the user does changes the pick: a device that drops out for a
    /// moment doesn't, nor does one that is chosen but can't be used yet.
    func testAPickChangesOnlyByWhatTheUserDoes() {
        let (server, other) = (Place.device("a"), Place.device("b"))
        let small = ModelChoice(agent: .pi, model: "s/a", effort: "")
        var pick = NewChatPick()
        pick.pick(small, on: server)
        // The server is gone, the chat would run here, and it comes back.
        pick.arrive(on: .mac, runsLocal: false)
        pick.arrive(on: server, runsLocal: true)
        XCTAssertEqual(pick.choice, small)
        XCTAssertEqual(pick.place, server)

        // Another device has its own local models, and keeps to them.
        pick.choose(other)
        XCTAssertEqual(pick.choice, small, "not there yet, as without a folder")
        pick.arrive(on: other, runsLocal: true)
        let theirs = ModelChoice(agent: .pi, model: "", effort: "")
        XCTAssertEqual(pick.choice, theirs)
        pick.arrive(on: .mac, runsLocal: false)
        XCTAssertEqual(pick.choice, theirs)

        // The user's own change to one without any follows the default there.
        pick.choose(.mac)
        pick.arrive(on: .mac, runsLocal: false)
        XCTAssertNil(pick.choice)

        // A cloud agent goes along, its model doesn't.
        pick.pick(ModelChoice(agent: .codex, model: "x", effort: "high", account: "codex:b"), on: .mac)
        pick.choose(server)
        pick.arrive(on: server, runsLocal: true)
        XCTAssertEqual(pick.choice, ModelChoice(agent: .codex, model: "", effort: "", account: "codex:b"))
    }
}
