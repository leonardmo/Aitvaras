import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the Model chip shows and offers (#282): the agent, a model from the
/// list its CLI reported on the device that runs the chat, and an effort the model accepts. The
/// core checks every choice again; this only decides what the menu shows.
struct ModelChoice: Equatable {
    var agent: ChatAgent
    /// Empty: the CLI's own default (its CLI listed no models).
    var model: String
    var effort: String
    /// The account when it isn't the agent's first one (#344).
    var account: String?

    /// The account's id, as the core stores it.
    var backend: String { account ?? agent.backend }

    /// A new chat's choice: the remembered one where the list still has
    /// it, else the CLI's default model with its default effort.
    static func pinned(
        agent: ChatAgent, model: String, effort: String, account: String? = nil, in models: [ChatModel]
    ) -> ModelChoice {
        guard !models.isEmpty else { return ModelChoice(agent: agent, model: "", effort: "", account: account) }
        let info = models.first { $0.id == model } ?? models.first { $0.isDefault } ?? models[0]
        return ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info), account: account)
    }

    /// What a new chat starts with. `here`: it runs on this Mac, whose
    /// project default is known and pinned. Another device applies its own
    /// when the user picks no model (its project's, or the last one picked
    /// there), so the chip names none then (#282).
    static func forNewChat(
        agent: ChatAgent, account: String? = nil, picked: ModelChoice?, projectDefault: ModelChoice?, here: Bool,
        in models: [ChatModel]
    ) -> ModelChoice {
        let backend = account ?? agent.backend
        let picked = picked?.backend == backend ? picked : nil
        guard here || picked?.model.isEmpty == false else {
            return ModelChoice(agent: agent, model: "", effort: "", account: account)
        }
        let chosen = picked ?? (projectDefault?.backend == backend ? projectDefault : nil)
        return .pinned(
            agent: agent, model: chosen?.model ?? "", effort: chosen?.effort ?? "", account: account, in: models)
    }

    /// The effort to keep on `model`: the chosen one where it accepts it,
    /// else its default (effort follows the model).
    static func effort(_ chosen: String, for model: ChatModel) -> String {
        if model.efforts.isEmpty { return "" }
        if model.efforts.contains(chosen) { return chosen }
        return model.defaultEffort ?? ""
    }

    /// What a new chat is started with: with no list to choose from, `nil`
    /// leaves the model to the core, which knows the project's setting.
    var sentModel: String? { model.isEmpty ? nil : model }
    var sentEffort: String? { model.isEmpty ? nil : effort }

    /// This choice with another model, keeping the effort where it can.
    func with(model info: ChatModel) -> ModelChoice {
        ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info), account: account)
    }

    /// The model is no longer in its CLI's list.
    func isRetired(in models: [ChatModel]) -> Bool {
        !model.isEmpty && !models.isEmpty && !models.contains { $0.id == model }
    }

    /// Send waits for another model. Not while the chat's device is out of
    /// reach: no other can be picked then, and the message waits and runs
    /// on the CLI's default there.
    func holdsSend(in models: [ChatModel], reachable: Bool) -> Bool {
        reachable && isRetired(in: models)
    }

    /// No model named: the CLI's own default.
    static let cliDefault = "Default model"
    /// No model named for a new chat on another device, which picks it.
    static let deviceChoice = "Device's choice"

    /// The model's name; `unnamed` stands for no model.
    func name(in models: [ChatModel], unnamed: String = Self.cliDefault) -> String {
        models.first { $0.id == model }?.name ?? (model.isEmpty ? unnamed : model)
    }

    /// The effort that applies: the chosen one, else the model's default
    /// (M2). Empty for a model without effort levels.
    func shownEffort(in models: [ChatModel]) -> String {
        guard let info = models.first(where: { $0.id == model }), !info.efforts.isEmpty else { return effort }
        return effort.isEmpty ? info.defaultEffort ?? "" : effort
    }

    /// Agent, model and effort, for tooltips and VoiceOver.
    func title(in models: [ChatModel], unnamed: String = Self.cliDefault) -> String {
        let effort = shownEffort(in: models)
        return [agent.shortTitle, name(in: models, unnamed: unnamed), effort.isEmpty ? nil : effort.capitalized]
            .compactMap { $0 }
            .joined(separator: ", ")
    }
}

/// What switching a running chat to another agent does (#282).
struct AgentSwitch: Equatable {
    /// It kept a session in this chat, which switching back resumes.
    var hasSession: Bool
    /// Messages it would catch up on, where known: reading the whole chat
    /// for an agent that never ran here waits until it's picked.
    var messages: UInt64?

    /// "Has a session, 12 new" or "Starts fresh, 212 messages"
    /// under the agent's name.
    var summary: String {
        if hasSession { return "Has a session, \(messages ?? 0) new" }
        return messages.map { "Starts fresh, \($0) messages" } ?? "Starts fresh"
    }

    /// Every other agent in `agents`, from the chat's live state.
    static func of(
        _ agents: [ChatAgent], running: ChatAgent, sessions: [BackendSessionView], handover: HandoverView?
    ) -> [ChatAgent: AgentSwitch] {
        var out: [ChatAgent: AgentSwitch] = [:]
        for agent in agents where agent != running {
            if let session = sessions.first(where: { $0.agent == agent }) {
                out[agent] = AgentSwitch(hasSession: true, messages: session.newMessages)
            } else {
                out[agent] = AgentSwitch(
                    hasSession: false, messages: handover?.to == agent ? handover?.messages : nil)
            }
        }
        return out
    }
}

extension ChatAgent {
    /// The agent mark's word on the chip.
    var shortTitle: String {
        switch self {
        case .claudeCode: "Claude"
        case .codex: "Codex"
        }
    }

    /// Its mark says where it runs, not whose it is (agent-identity.md).
    var symbol: String { "cloud" }

    static let all: [ChatAgent] = [.claudeCode, .codex]
}

/// An agent in the picker's first column: each account has its own row once
/// the device has several of one agent.
struct AgentOption: Identifiable, Equatable {
    let agent: ChatAgent
    /// `nil` for the agent's first account.
    var account: String?
    let title: String
    let models: [ChatModel]

    var id: String { account ?? agent.backend }

    /// The accounts of `agents` where they are known, else one row each.
    static func all(
        _ agents: [ChatAgent], accounts: [AgentAccount], models: [ChatAgent: [ChatModel]]
    ) -> [AgentOption] {
        agents.flatMap { agent -> [AgentOption] in
            let own = accounts.filter { $0.agent == agent }
            guard !own.isEmpty else {
                return [AgentOption(agent: agent, title: agent.title, models: models[agent] ?? [])]
            }
            return own.map { account in
                AgentOption(
                    agent: agent, account: account.id == agent.backend ? nil : account.id, title: account.title,
                    models: account.models.isEmpty ? models[agent] ?? [] : account.models)
            }
        }
    }
}

/// The Model chip and its picker (M1): three columns, agent, then its
/// models, then the chosen model's effort levels. `agents` lists the agents
/// it may switch to: in a running chat, another one catches up on what it
/// missed (#282).
struct ModelChip: View {
    let choice: ModelChoice
    let models: [ChatAgent: [ChatModel]]
    let agents: [ChatAgent]
    /// The accounts set up on the device that runs the chat.
    var accounts: [AgentAccount] = []
    /// In a running chat: what switching to each other agent does, for
    /// the dot after its name and the line under it.
    var switching: [ChatAgent: AgentSwitch] = [:]
    /// A change waits for the next turn.
    var pending = false
    /// The chat's device can take a change now.
    var reachable = true
    /// A new chat on another device: no model picked leaves it to that one.
    var leavesToDevice = false
    /// The chat's account was removed there.
    var gone = false
    let choose: (ModelChoice) -> Void

    private var options: [AgentOption] { AgentOption.all(agents, accounts: accounts, models: models) }
    private var current: [ChatModel] {
        options.first { $0.id == choice.backend }?.models ?? models[choice.agent] ?? []
    }
    private var unnamed: String { leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault }
    private var retired: Bool { choice.isRetired(in: current) }

    var body: some View {
        let effort = choice.shownEffort(in: current)
        ChipPicker(chip: Chip(
            text: gone ? "Pick an agent" : retired ? "\(choice.model) is retired" : choice.name(in: current, unnamed: unnamed),
            symbol: gone || retired ? "exclamationmark.triangle" : pending ? "clock" : choice.agent.symbol,
            tone: gone || retired ? .risk : .neutral, opensMenu: true,
            detail: gone || retired || effort.isEmpty ? nil : effort.capitalized)
        ) { close in
            ModelColumns(
                choice: choice, options: options, switching: switching, leavesToDevice: leavesToDevice
            ) { picked, done in
                choose(picked)
                if done { close() }
            }
        }
        .help(help)
        .accessibilityLabel(choice.title(in: current, unnamed: unnamed))
    }

    private var help: String {
        // The account by name, where there is one.
        let account = accounts.first { $0.id == choice.account }?.title
        let title = [account, choice.title(in: current, unnamed: unnamed)].compactMap { $0 }.joined(separator: ", ")
        if gone { return "This chat's account was removed. Pick another agent to go on." }
        if retired {
            return reachable ? "Retired: pick another model" : "Retired: the next message uses the default"
        }
        if pending { return "\(title), from the next message" }
        return title
    }
}

/// The picker's three columns. Choosing a model keeps the effort where the
/// model accepts it; the effort column is there only for a model with
/// effort levels (Q4).
struct ModelColumns: View {
    let choice: ModelChoice
    let options: [AgentOption]
    var switching: [ChatAgent: AgentSwitch] = [:]
    var leavesToDevice = false
    /// The new choice, and whether the picker is done.
    let choose: (ModelChoice, Bool) -> Void

    /// The agent whose models are shown, before one is picked.
    @State private var browsing: String?

    private var shown: AgentOption {
        options.first { $0.id == browsing ?? choice.backend }
            ?? AgentOption(agent: choice.agent, account: choice.account, title: choice.agent.title, models: [])
    }
    private var list: [ChatModel] { shown.models }
    private var isChosen: Bool { shown.id == choice.backend }
    /// The chosen model, when it's of the agent shown.
    private var picked: ChatModel? {
        isChosen ? list.first { $0.id == choice.model } : nil
    }

    static let columnWidth: CGFloat = 140
    static let effortWidth: CGFloat = 116

    var body: some View {
        HStack(alignment: .top, spacing: AitvarasTokens.Space.s) {
            column("Agent") {
                ForEach(options) { item in
                    // Kept sessions are known per agent, not per account.
                    let session = item.account == nil ? switching[item.agent] : nil
                    PickerRow(title: item.title, detail: session?.summary, selected: item == shown, opens: true) {
                        browsing = item.id
                    } icon: {
                        PickerMark(symbol: item.agent.symbol, selected: item == shown)
                    } extra: {
                        if session?.hasSession == true {
                            Circle()
                                .fill(AitvarasTokens.Color.Text.secondary)
                                .frame(width: AitvarasTokens.Icon.badgeSm, height: AitvarasTokens.Icon.badgeSm)
                        }
                    }
                }
            }
            // Named after the agent on its left, whose models these are.
            column("\(shown.title) models") {
                if leavesToDevice || list.isEmpty {
                    PickerRow(
                        title: leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault,
                        selected: isChosen && choice.model.isEmpty
                    ) {
                        choose(ModelChoice(agent: shown.agent, model: "", effort: "", account: shown.account), true)
                    } icon: { EmptyView() }
                }
                ForEach(list.filter { !$0.more }, id: \.id, content: modelRow)
                let more = list.filter(\.more)
                if !more.isEmpty {
                    PickerTitle(text: "More").padding(.top, AitvarasTokens.Space.sm)
                    ForEach(more, id: \.id, content: modelRow)
                }
            }
            if let picked, !picked.efforts.isEmpty {
                column("Effort", width: Self.effortWidth) {
                    let current = choice.shownEffort(in: list)
                    ForEach(Array(picked.efforts.enumerated()), id: \.element) { index, effort in
                        PickerRow(title: effort.capitalized, selected: effort == current) {
                            choose(
                                ModelChoice(
                                    agent: choice.agent, model: choice.model, effort: effort, account: choice.account),
                                true)
                        } icon: {
                            EffortBars(level: index + 1, of: picked.efforts.count, selected: effort == current)
                        } extra: {
                            if effort == picked.defaultEffort {
                                Text("Default")
                                    .font(.aitvaras(.caption))
                                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            }
                        }
                    }
                }
            }
        }
    }

    private func modelRow(_ model: ChatModel) -> some View {
        PickerRow(
            title: model.name, detail: model.description,
            selected: isChosen && choice.model == model.id
        ) {
            let base = isChosen
                ? choice : ModelChoice(agent: shown.agent, model: "", effort: "", account: shown.account)
            choose(base.with(model: model), model.efforts.isEmpty)
            browsing = nil
        } icon: { EmptyView() }
    }

    private func column(
        _ title: String, width: CGFloat = Self.columnWidth, @ViewBuilder rows: () -> some View
    ) -> some View {
        VStack(alignment: .leading, spacing: PickerMetrics.gap) {
            PickerTitle(text: title)
            rows()
        }
        // At least `width`, wider for a long name: nothing is cut off.
        .frame(minWidth: width, alignment: .topLeading)
        .fixedSize(horizontal: true, vertical: false)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }
}

/// An effort level as bars, more of them filled the higher it is.
struct EffortBars: View {
    let level: Int
    let of: Int
    var selected = false

    var body: some View {
        HStack(alignment: .bottom, spacing: 2) {
            ForEach(1...max(of, 1), id: \.self) { bar in
                Capsule()
                    .fill(bar <= level ? filled : AnyShapeStyle(AitvarasTokens.Color.Fill.pressed))
                    .frame(width: 3, height: 3 + 8 * CGFloat(bar) / CGFloat(max(of, 1)))
            }
        }
        .frame(width: PickerMetrics.mark)
        .accessibilityHidden(true)
    }

    private var filled: AnyShapeStyle {
        AnyShapeStyle(selected ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Color.Text.secondary)
    }
}
