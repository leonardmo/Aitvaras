import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The composer's row and its usage figures.
struct ComposerSection: View {
    private let calm = [reading("5h", "5 hours", 22), reading("W", "Week", 13)]
    private let busy = [reading("5h", "5 hours", 64), reading("W", "Week", 88)]
    private let outdated = [reading("5h", "5 hours", nil), reading("W", "Week", 100)]

    var body: some View {
        sample("Usage: low, elevated and high, after a reset, one limit only") {
            HStack(spacing: AitvarasTokens.Space.sm) {
                UsageCapsule(readings: calm)
                UsageCapsule(readings: busy)
                UsageCapsule(readings: outdated)
                UsageCapsule(readings: [busy[1]])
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
                switching: [.codex: AgentSwitch(hasSession: true, messages: 12)],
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
        sample("Switching the agent: the catch-up line, the card over budget, Summarize greyed and running") {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
                CatchUpLine(handover: Self.handover(card: nil))
                Self.card(blocked: nil, summarizing: false)
                Self.card(blocked: "Claude Code is at its usage limit", summarizing: false)
                Self.card(blocked: nil, summarizing: true)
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
                UsageDetails(agent: "Claude", readings: Self.paced, now: Self.noon)
                    .environment(\.calendar, Self.utc)
                    .environment(\.locale, Locale(identifier: "en_GB"))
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

    var row: some View { row(device: "This Mac", model: "sonnet") }

    private var longNames: some View {
        row(device: "Studio computer", model: "long")
    }

    private func row(device: String, model: String) -> some View {
        ComposerControls {
            Image(systemName: "paperclip")
                .frame(width: AitvarasTokens.Control.heightSm, height: AitvarasTokens.Control.heightSm)
        } chips: {
            Chip(text: device, symbol: "laptopcomputer", opensMenu: true, shortens: true)
            ModelChip(choice: ModelChoice(agent: .claudeCode, model: model, effort: "high"),
                      models: Self.longNamed, agents: ChatAgent.all) { _ in }
            Chip(text: "Auto", symbol: "sparkle", opensMenu: true)
        } meters: { fold in
            if fold == .full {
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
    private static let models: [ChatAgent: [ChatModel]] = [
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
            short: "5h", name: "5 hours", percent: 64, resets: noon.addingTimeInterval(3 * 3600), length: 5 * 3600),
        UsageReading(
            short: "W", name: "Week", percent: 13, resets: noon.addingTimeInterval(4 * 86_400), length: 7 * 86_400),
    ]

    private static func reading(_ short: String, _ name: String, _ percent: Int?) -> UsageReading {
        UsageReading(short: short, name: name, percent: percent, resets: nil)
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
