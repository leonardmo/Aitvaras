import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The composer's row and its usage figures.
struct ComposerSection: View {
    private let calm = [reading("5h", "5 hours", 22), reading("W", "Week", 13)]
    private let busy = [reading("5h", "5 hours", 64), reading("W", "Week", 88)]
    private let outdated = [reading("5h", "5 hours", nil), reading("W", "Week", 100)]

    /// A stored choice names its server by its ID.
    private static func serverId(_ n: String) -> String { "00000000-0000-0000-0000-00000000000\(n)" }
    private static func localChoice(_ text: String) -> String {
        let parts = text.split(separator: "/", maxSplits: 1).map(String.init)
        return "\(serverId(parts[0]))/\(parts[1])"
    }

    private static func server(
        _ n: String, _ name: String, _ address: String, kind: ModelServerKind?, trust: ModelServerTrust?,
        problem: String? = nil, _ models: [(String, UInt64?, Bool?, String?)]
    ) -> ModelServerRow {
        ModelServerRow(
            id: serverId(n), name: name, address: address, checking: false, problem: problem, kind: kind, trust: trust,
            confirmable: trust == .unconfirmed ? "sample" : nil,
            models: models.map { id, context, running, note in
                let unusable = note == nil || note == unread ? nil : "No tools"
                return ServerModel(
                    id: id, contextTokens: context, maxContextTokens: nil, images: nil, tools: unusable == nil,
                    running: running, local: trust == .thisDevice, coding: unusable == nil ? .yes : .noTools,
                    choice: localChoice("\(n)/\(id)"), unusable: unusable, note: note)
            })
    }

    private static let unread = "Couldn't read its size. Load and check"

    static let local = LocalModels(servers: [
        server("1", "Ollama", "http://127.0.0.1:11434", kind: .ollama, trust: .thisDevice, [
            ("qwen3:4b", 32_768, true, nil), ("gemma3:12b", nil, false, nil), ("hf.co/example/long-model-name-mlx:4bit", nil, false, unread),
            ("tiny:1b", nil, false, "Can't use tools, which a chat needs. Pick another model"),
        ]),
        server("2", "Workshop", "http://192.0.2.10:1234", kind: .lmStudio, trust: .unconfirmed, [
            ("llama:8b", 65_536, true, nil),
        ]),
        server("3", "Attic", "http://192.0.2.11:8080", kind: nil, trust: nil,
               problem: "Nothing answers at this address.", []),
    ])

    private static let speech: [Float] = (0..<90).map { abs(sin(Float($0) * 0.9) * sin(Float($0) * 0.23 + 1)) }
    private static let speechModels = [
        SpeechModelState.missing, .downloading(done: 210_000_000),
        .paused(done: 210_000_000, why: "The connection was lost."), .ready,
    ].map { SpeechModel(name: "Parakeet v3", size: 668_757_119, state: $0) }

    var body: some View {
        sample("Usage: low, elevated and high, after a reset, one limit only, the model's own") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                UsageCapsule(readings: calm)
                UsageCapsule(readings: busy)
                UsageCapsule(readings: outdated)
                UsageCapsule(readings: [busy[1]])
                UsageCapsule(readings: calm + [Self.reading("Opus", "Opus, week", 88)])
            }
        }
        sample("Context, and both in one") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                ContextPill(used: 0.35)
                MiniUsageCapsule(readings: busy, context: 0.35)
                MiniUsageCapsule(readings: calm)
                MiniUsageCapsule(readings: [], context: 0.72)
            }
        }
        sample("A local model: context, speed instead of limits, and both in one") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                ContextPill(used: 0.35)
                SpeedPill(tokensPerSecond: 42)
                SpeedPill(tokensPerSecond: nil)
                MiniUsageCapsule(readings: [], context: 0.35)
            }
        }
        sample("Model chip on local models: here, counts as cloud, server away, model gone") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                ForEach(["1/qwen3:4b", "2/llama:8b", "3/away:8b", "1/removed:7b"], id: \.self) { model in
                    ModelChip(choice: ModelChoice(agent: .pi, model: Self.localChoice(model), effort: ""),
                              models: Self.models, agents: ChatAgent.all, local: Self.local) { _ in }
                }
            }
        }
        sample("Local models in the picker, and without any server") {
            Self.panel(ModelColumns(
                choice: ModelChoice(agent: .pi, model: Self.localChoice("1/qwen3:4b"), effort: ""),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: Self.models),
                usage: ["claude": calm], local: Self.local) { _, _ in })
            Self.panel(ModelColumns(
                choice: ModelChoice(agent: .pi, model: "", effort: ""),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: Self.models),
                local: LocalModels(servers: [])) { _, _ in })
        }
        sample("A restricted chat: its sign, and the picker") {
            RestrictedBadge(canLift: true) {}
            Self.panel(ModelColumns(
                choice: ModelChoice(agent: .pi, model: Self.localChoice("1/qwen3:4b"), effort: ""),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: Self.models),
                usage: ["claude": calm], local: Self.local, newChat: {}) { _, _ in })
        }
        sample("Model servers on a device's page") {
            ModelServerRows(servers: Self.local.servers).frame(width: 600)
        }
        sample("Dictation: the mic, recording, becoming text") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    MicButton(recording: false) {}
                    MicButton(recording: true) {}
                }
                HStack(spacing: AitvarasTokens.Space.sm) {
                    SoundWave(levels: Self.speech)
                    Text(verbatim: "0:12").font(.aitvaras(.footnote)).monospacedDigit()
                }
                DictationStrip(records: false) {}.frame(height: AitvarasTokens.Control.heightLg)
            }
            .frame(width: 600)
        }
        sample("The speech model on this Mac's page: before, on its way, cut off, there") {
            VStack(spacing: AitvarasTokens.Space.md) {
                ForEach(Array(Self.speechModels.enumerated()), id: \.offset) { SpeechModelRow(model: $0.element) }
            }
            .frame(width: 600)
        }
        sample("Web search on a device's page: none, set up, off") {
            VStack(spacing: AitvarasTokens.Space.md) {
                WebSearchRow(view: WebSearchView(service: nil, webAccess: true))
                WebSearchRow(view: WebSearchView(service: WebSearchService(
                    kind: .searxng, name: "SearXNG", address: "http://127.0.0.1:8888", problem: nil), webAccess: true))
                WebSearchRow(view: WebSearchView(service: WebSearchService(
                    kind: .brave, name: "Brave Search", address: nil, problem: nil), webAccess: false))
            }
            .frame(width: 600)
        }
        sample("Model chip: chosen model and effort, a change waiting for the next turn, a retired model, a CLI that lists none") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                ModelChip(choice: ModelChoice(agent: .claudeCode, model: "sonnet", effort: "high"),
                          models: Self.models, agents: ChatAgent.all) { _ in }
                ModelChip(choice: ModelChoice(agent: .claudeCode, model: "haiku", effort: "low"),
                          models: Self.models, agents: [.claudeCode], pending: true) { _ in }
                ModelChip(choice: ModelChoice(agent: .claudeCode, model: "opus-old", effort: ""),
                          models: Self.models, agents: [.claudeCode]) { _ in }
                ModelChip(choice: ModelChoice(agent: .codex, model: "", effort: ""),
                          models: Self.models, agents: [.codex]) { _ in }
            }
        }
        sample("An additional account: with room, then the effort goes, then the name; and several accounts in the picker") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) { accountRows }
            Self.accountsPicker
        }
        sample("The three pickers, open") {
            HStack(alignment: .bottom, spacing: AitvarasTokens.Space.md) {
                Self.panel(PickerList(title: "Runs on", options: [
                    PickerOption(id: "mac", symbol: "laptopcomputer", title: "This Mac",
                                 detail: "Claude Code, Codex", selected: true) {},
                    PickerOption(id: "server", symbol: "server.rack", title: "Home server", detail: "Claude Code") {},
                    PickerOption(id: "old", symbol: "laptopcomputer", title: "Old laptop", detail: "Offline",
                                 enabled: false) {},
                ]))
                Self.modes(ModeState(mode: .auto))
            }
            Self.panel(ModelColumns(
                choice: ModelChoice(agent: .claudeCode, model: "sonnet", effort: "high"),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: Self.models),
                switching: ["codex": Self.note("codex", "12 new", "Has a session, 12 new")],
                usage: ["claude": busy, "codex": calm],
                sizes: [.claudeCode: ["sonnet": 1_000_000, "haiku": 200_000]]) { _, _ in })
            Self.panel(ModelColumns(
                choice: ModelChoice(agent: .claudeCode, model: "sonnet", effort: "high"),
                options: AgentOption.all(ChatAgent.all, accounts: [], models: Self.models),
                usage: ["claude": calm], problems: ["codex": "Signed out"]) { _, _ in })
        }
        sample("Full access: its two lengths, with a limit, without one, and a turn that outlives it") {
            HStack(alignment: .bottom, spacing: AitvarasTokens.Space.md) {
                Self.modes(ModeState(mode: .auto), choosesLength: true)
                Self.modes(ModeState(mode: .fullAccess, endsMs: 1), minutes: 42)
            }
            HStack(alignment: .bottom, spacing: AitvarasTokens.Space.md) {
                Self.modes(ModeState(mode: .fullAccess, open: true, turnStays: true))
                Self.modes(ModeState(mode: .ask, turnStays: false))
            }
            ModeChip(state: ModeState(mode: .fullAccess, open: true), pick: { _ in }, end: {})
        }
        sample("On a local model: the permanent lines, leaving the sandbox, back into it, and the first warning") {
            HStack(alignment: .bottom, spacing: AitvarasTokens.Space.md) {
                Self.modes(ModeState(mode: .ask, local: true))
                Self.modes(
                    ModeState(mode: .fullAccess, endsMs: 1, local: true, sandbox: SandboxChoice(outside: false)),
                    minutes: 42)
            }
            HStack(alignment: .bottom, spacing: AitvarasTokens.Space.md) {
                Self.modes(ModeState(
                    mode: .fullAccess, open: true, local: true, sandbox: SandboxChoice(outside: true)))
                Self.modes(ModeState(
                    mode: .fullAccess, open: true, local: true, sandbox: SandboxChoice(outside: true, turnRuns: true)))
            }
            LocalModelNotice {}.frame(width: 600)
            GallerySample.newerModel.frame(width: 600)
        }
        sample("Switching the agent: the catch-up line, the card over budget, Summarize greyed and running") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                CatchUpLine(handover: Self.handover(card: nil))
                Self.card(blocked: nil, summarizing: false)
                Self.card(blocked: "Claude Code is at its usage limit", summarizing: false)
                Self.card(blocked: nil, summarizing: true)
            }
            .frame(width: 600)
        }
        sample("What starts the chat by itself, and a chat that doesn't") {
            VStack(spacing: AitvarasTokens.Space.sm) {
                NextStartRow(start: .subchats(count: 1), now: Self.noon, resume: {}, stop: {})
                NextStartRow(start: .never, now: Self.noon, resume: {}, stop: {})
            }
            .frame(width: 600)
        }
        sample("The row with room, less room and little room") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                row.frame(width: 640)
                row.frame(width: 440)
                row.frame(width: 300)
            }
        }
        sample("Long names with room, and shortened before the usage folds") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                longNames.frame(width: 700)
                longNames.frame(width: 620)
            }
        }
        sample("Usage details: ahead of pace, and within it") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                Self.details
                MeterRow(
                    name: "Context", value: "72%", fraction: 0.72, gradient: AitvarasTokens.Gradient.dusk,
                    note: "Aitvaras added 4 KB since the last reset")
            }
            .padding(AitvarasTokens.Space.lg)
            .frame(width: 230)
            .background(
                AitvarasTokens.Color.Surface.card,
                in: .rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
        }
    }

    static func card(blocked: String?, summarizing: Bool) -> HandoverCard {
        let card = HandoverCardView(
            queued: nil, summarizeBlocked: blocked, summarizing: summarizing, failed: nil)
        return HandoverCard(handover: handover(card: card), card: card) { _ in }
    }

    private static func handover(card: HandoverCardView?) -> HandoverView {
        HandoverView(
            from: .claudeCode, to: .codex, messages: 212, tokens: 80_000, budget: 50_000, overBudget: true,
            everything: true, card: card)
    }

    private static func modes(_ state: ModeState, minutes: Int? = nil, choosesLength: Bool = false) -> some View {
        panel(ModePanel(
            state: state, minutes: minutes, pick: { _ in }, addHour: {}, end: {}, close: {},
            choosesLength: choosesLength))
    }

    /// A picker's panel as its popover shows it.
    private static func panel(_ content: some View) -> some View {
        content
            .pickerSurface()
            .background { PickerBackdrop() }
            .clipShape(.rect(cornerRadius: PickerMetrics.panelRadius))
            .tokenShadow(AitvarasTokens.Shadow.popover)
    }

    var row: some View { row(model: "sonnet") }

    /// One chat of an additional account, at three widths.
    @ViewBuilder var accountRows: some View {
        ForEach([700, 600, 480] as [CGFloat], id: \.self) { width in
            row(model: "sonnet", account: "claude@work").frame(width: width)
        }
    }

    private static func note(_ account: String, _ short: String, _ full: String) -> SwitchNote {
        SwitchNote(account: account, short: short, full: full)
    }

    private static func account(_ id: String, _ agent: ChatAgent, _ title: String, _ name: String) -> AgentAccount {
        AgentAccount(
            id: id, agent: agent, title: title, name: name, state: .signedIn, problem: nil, version: nil,
            models: models[agent] ?? [], modelsProblem: nil)
    }

    static let accounts = [
        account("claude", .claudeCode, "Claude Code", ""),
        account("claude@work", .claudeCode, "Claude Code (Work)", "Work"),
        account("codex", .codex, "Codex", ""),
        account("codex@work", .codex, "Codex (Work)", "Work"),
    ]

    /// A running chat on an additional account, with a note on every other.
    static var accountsPicker: some View {
        panel(ModelColumns(
            choice: ModelChoice(agent: .claudeCode, model: "sonnet", effort: "high", account: "claude@work"),
            options: AgentOption.all(ChatAgent.all, accounts: accounts, models: models),
            switching: [
                "claude": note("claude", "12 new", "Has a session, 12 new"),
                "codex": note("codex", "Up to date", "Has a session, 0 new"),
                "codex@work": note("codex@work", "New here", "Starts fresh"),
            ],
            usage: ["claude": [reading("5h", "5 hours", 22)], "claude@work": [reading("5h", "5 hours", 64)]]) { _, _ in })
    }

    /// The account's windows, then the limits of single models.
    static var details: some View {
        UsageDetails(agent: "Claude", readings: paced, now: noon)
            .environment(\.calendar, utc)
            .environment(\.locale, Locale(identifier: "en_GB"))
    }

    private var longNames: some View {
        row(device: "Studio computer", model: "long")
    }

    /// Without a device the chat runs on this Mac.
    private func row(device: String? = nil, model: String, account: String? = nil) -> some View {
        ComposerControls {
            Image(systemName: "paperclip")
                .frame(width: AitvarasTokens.Control.heightSm, height: AitvarasTokens.Control.heightSm)
        } chips: {
            Chip(text: device ?? "This Mac", symbol: "laptopcomputer", opensMenu: true, shortens: true,
                 iconOnly: device == nil)
            ModelChip(choice: ModelChoice(agent: .claudeCode, model: model, effort: "high", account: account),
                      models: Self.longNamed, agents: ChatAgent.all,
                      accounts: account == nil ? [] : Self.accounts) { _ in }
            ModeChip(state: ModeState(mode: .auto), pick: { _ in }, end: {})
        } meters: { fold in
            if fold.hasWholeUsage {
                ContextPill(used: 0.35)
                UsageCapsule(readings: busy)
            } else {
                MiniUsageCapsule(readings: busy, context: 0.35)
            }
        }
        .frame(height: AitvarasTokens.Composer.sendSize)
        .padding(.horizontal, AitvarasTokens.Space.sm)
        .background(
            AitvarasTokens.Color.Surface.card,
            in: .rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
    }

    /// A Claude Code list as its CLI reports one; Codex lists none here.
    static let models: [ChatAgent: [ChatModel]] = [
        .claudeCode: [
            ChatModel(id: "sonnet", name: "Sonnet", description: "Everyday work", efforts: ["low", "medium", "high"],
                      defaultEffort: nil, isDefault: true, more: false),
            ChatModel(id: "haiku", name: "Haiku", description: "Fastest", efforts: ["low", "medium", "high"],
                      defaultEffort: nil, isDefault: false, more: false),
        ],
    ]

    /// Only for the row that shortens it; the pickers' samples stay as they are.
    private static let longNamed = [ChatAgent.claudeCode: models[.claudeCode, default: []] + [
        ChatModel(id: "long", name: "Long coding model", description: "", efforts: ["low", "medium", "high"],
                  defaultEffort: nil, isDefault: false, more: false),
    ]]

    private static let utc: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        return calendar
    }()
    /// A Tuesday, 12:00 UTC.
    private static let noon = Date(timeIntervalSince1970: 1_699_963_200)
    /// 2 of 5 hours and 3 of 7 days passed.
    private static let paced = [
        UsageReading(
            id: "5h", short: "5h", name: "5 hours", percent: 64, resets: noon.addingTimeInterval(3 * 3600), length: 5 * 3600),
        UsageReading(
            id: "W", short: "W", name: "Week", percent: 13, resets: noon.addingTimeInterval(4 * 86_400), length: 7 * 86_400),
        UsageReading(
            id: "opus", short: "Opus", name: "Opus, week", percent: 38, resets: noon.addingTimeInterval(4 * 86_400),
            length: 7 * 86_400),
    ]

    private static func reading(_ short: String, _ name: String, _ percent: Int?) -> UsageReading {
        UsageReading(id: name, short: short, name: name, percent: percent, resets: nil)
    }

    private func sample(_ caption: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Text(caption)
                .font(.system(size: AitvarasTokens.Text.caption))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            content()
        }
    }
}
