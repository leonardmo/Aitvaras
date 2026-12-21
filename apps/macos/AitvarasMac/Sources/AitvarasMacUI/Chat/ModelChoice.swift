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

    /// A new chat's choice: the remembered one where the list still has
    /// it, else the CLI's default model with its default effort.
    static func pinned(agent: ChatAgent, model: String, effort: String, in models: [ChatModel]) -> ModelChoice {
        guard !models.isEmpty else { return ModelChoice(agent: agent, model: "", effort: "") }
        let info = models.first { $0.id == model } ?? models.first { $0.isDefault } ?? models[0]
        return ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info))
    }

    /// What a new chat starts with. `here`: it runs on this Mac, whose
    /// project default is known and pinned. Another device applies its own
    /// when the user picks no model (its project's, or the last one picked
    /// there), so the chip names none then (#282).
    static func forNewChat(
        agent: ChatAgent, picked: ModelChoice?, projectDefault: ModelChoice?, here: Bool, in models: [ChatModel]
    ) -> ModelChoice {
        let picked = picked?.agent == agent ? picked : nil
        guard here || picked?.model.isEmpty == false else { return ModelChoice(agent: agent, model: "", effort: "") }
        let chosen = picked ?? (projectDefault?.agent == agent ? projectDefault : nil)
        return .pinned(agent: agent, model: chosen?.model ?? "", effort: chosen?.effort ?? "", in: models)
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
        ModelChoice(agent: agent, model: info.id, effort: Self.effort(effort, for: info))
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
    /// (design/PRINCIPLES.md: tooltips are short).
    var tooltip: String {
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

    static let all: [ChatAgent] = [.claudeCode, .codex]
}

/// The Model chip and its picker (M1): three columns, agent, then its
/// models, then the chosen model's effort levels. `agents` lists the agents
/// it may switch to: in a running chat, another one catches up on what it
/// missed (#282).
struct ModelChip: View {
    let choice: ModelChoice
    let models: [ChatAgent: [ChatModel]]
    let agents: [ChatAgent]
    /// In a running chat: what switching to each other agent does, for
    /// the dot after its name and its tooltip.
    var switching: [ChatAgent: AgentSwitch] = [:]
    /// A change waits for the next turn.
    var pending = false
    /// The chat's device can take a change now.
    var reachable = true
    /// A new chat on another device: no model picked leaves it to that one.
    var leavesToDevice = false
    let choose: (ModelChoice) -> Void

    @State private var open = false

    private var current: [ChatModel] { models[choice.agent] ?? [] }
    private var unnamed: String { leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault }
    private var retired: Bool { choice.isRetired(in: current) }

    var body: some View {
        let effort = choice.shownEffort(in: current)
        Button { open.toggle() } label: {
            Chip(
                text: retired ? "\(choice.model) is retired" : choice.name(in: current, unnamed: unnamed),
                symbol: retired ? "exclamationmark.triangle" : pending ? "clock" : "cloud",
                tone: retired ? .risk : .neutral, opensMenu: true,
                detail: retired || effort.isEmpty ? nil : effort.capitalized)
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityLabel(choice.title(in: current, unnamed: unnamed))
        .popover(isPresented: $open, arrowEdge: .top) {
            ModelColumns(
                choice: choice, models: models, agents: agents, switching: switching,
                leavesToDevice: leavesToDevice
            ) { picked, done in
                choose(picked)
                if done { open = false }
            }
            .presentationBackground(AitvarasTokens.Color.Surface.card)
        }
    }

    private var help: String {
        let title = choice.title(in: current, unnamed: unnamed)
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
    let models: [ChatAgent: [ChatModel]]
    let agents: [ChatAgent]
    var switching: [ChatAgent: AgentSwitch] = [:]
    var leavesToDevice = false
    /// The new choice, and whether the picker is done.
    let choose: (ModelChoice, Bool) -> Void

    @State private var browsing: ChatAgent?

    private var agent: ChatAgent { browsing ?? choice.agent }
    private var list: [ChatModel] { models[agent] ?? [] }
    /// The chosen model, when it's of the agent shown.
    private var picked: ChatModel? {
        agent == choice.agent ? list.first { $0.id == choice.model } : nil
    }

    static let columnWidth: CGFloat = 168

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            column("Agent") {
                ForEach(agents, id: \.self) { item in
                    row(selected: item == agent, help: switching[item]?.tooltip ?? "") {
                        browsing = item
                    } label: {
                        Text(item.title)
                        if switching[item]?.hasSession == true {
                            Circle()
                                .fill(AitvarasTokens.Color.Text.secondary)
                                .frame(width: 6, height: 6)
                                .accessibilityLabel("Has a session")
                        }
                    }
                }
            }
            divider
            column("Model") {
                if leavesToDevice || list.isEmpty {
                    let title = leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault
                    row(selected: agent == choice.agent && choice.model.isEmpty) {
                        choose(ModelChoice(agent: agent, model: "", effort: ""), true)
                    } label: {
                        Text(title)
                    }
                }
                ForEach(list.filter { !$0.more }, id: \.id, content: modelRow)
                let more = list.filter(\.more)
                if !more.isEmpty {
                    Text("More")
                        .font(.aitvaras(.caption, weight: .medium))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .padding(.horizontal, AitvarasTokens.Space.sm)
                        .padding(.top, AitvarasTokens.Space.sm)
                    ForEach(more, id: \.id, content: modelRow)
                }
            }
            if let picked, !picked.efforts.isEmpty {
                divider
                column("Effort") {
                    let shown = choice.shownEffort(in: list)
                    ForEach(picked.efforts, id: \.self) { effort in
                        row(selected: effort == shown) {
                            choose(ModelChoice(agent: choice.agent, model: choice.model, effort: effort), true)
                        } label: {
                            Text(effort.capitalized)
                            if effort == picked.defaultEffort {
                                Text("Default").foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            }
                        }
                    }
                }
            }
        }
        .padding(AitvarasTokens.Space.sm)
        .fixedSize()
    }

    private func modelRow(_ model: ChatModel) -> some View {
        row(selected: agent == choice.agent && choice.model == model.id, help: model.description) {
            let base = choice.agent == agent ? choice : ModelChoice(agent: agent, model: "", effort: "")
            choose(base.with(model: model), model.efforts.isEmpty)
            browsing = nil
        } label: {
            Text(model.name)
        }
    }

    private var divider: some View {
        AitvarasTokens.Color.Line.separator
            .frame(width: 1)
            .padding(.vertical, AitvarasTokens.Space.xs)
    }

    private func column(_ title: String, @ViewBuilder rows: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
            Text(title)
                .font(.aitvaras(.caption, weight: .medium))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .padding(.horizontal, AitvarasTokens.Space.sm)
                .padding(.bottom, AitvarasTokens.Space.xs)
            rows()
        }
        .frame(width: Self.columnWidth, alignment: .topLeading)
        .padding(.horizontal, AitvarasTokens.Space.xs)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private func row(
        selected: Bool, help: String = "", action: @escaping () -> Void, @ViewBuilder label: () -> some View
    ) -> some View {
        Button(action: action) {
            HStack(spacing: AitvarasTokens.Space.s) {
                label()
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark")
                        .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                }
            }
            .font(.aitvaras(.body))
        }
        .buttonStyle(SidebarRowStyle(selected: selected))
        .help(help)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
