import AitvarasCore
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

    /// The chip's words: agent, model and effort, the parts that are set.
    /// `unnamed` stands for no model.
    func title(in models: [ChatModel], unnamed: String = Self.cliDefault) -> String {
        let name = models.first { $0.id == model }?.name ?? (model.isEmpty ? unnamed : model)
        return [agent.shortTitle, name, effort.isEmpty ? nil : effort.capitalized]
            .compactMap { $0 }
            .joined(separator: " · ")
    }
}

/// What switching a running chat to another agent does (#282).
struct AgentSwitch: Equatable {
    /// It kept a session in this chat, which switching back resumes.
    var hasSession: Bool
    /// Messages it would catch up on, where known: reading the whole chat
    /// for an agent that never ran here waits until it's picked.
    var messages: UInt64?

    /// "Has a session · 12 new" or "Starts fresh · 212 messages"
    /// (design/PRINCIPLES.md: tooltips are short).
    var tooltip: String {
        if hasSession { return "Has a session · \(messages ?? 0) new" }
        return messages.map { "Starts fresh · \($0) messages" } ?? "Starts fresh"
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

/// The chip and its glass menu: models grouped by agent, then Effort.
/// `agents` lists the agents it may switch to: in a running chat, another
/// one catches up on what it missed (#282).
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

    private var current: [ChatModel] { models[choice.agent] ?? [] }
    private var title: String {
        choice.title(in: current, unnamed: leavesToDevice ? ModelChoice.deviceChoice : ModelChoice.cliDefault)
    }
    private var retired: Bool { choice.isRetired(in: current) }

    var body: some View {
        ChipMenu(
            text: retired ? "\(choice.model) is retired" : title,
            symbol: retired ? "exclamationmark.triangle" : pending ? "clock" : "cloud",
            tone: retired ? .risk : .neutral
        ) {
            ForEach(agents, id: \.self) { agent in
                section(for: agent)
            }
            if let info = current.first(where: { $0.id == choice.model }), !info.efforts.isEmpty {
                Section("Effort") {
                    ForEach(info.efforts, id: \.self) { effort in
                        Toggle(isOn: Binding(
                            get: { effort == choice.effort },
                            set: { if $0 { choose(ModelChoice(agent: choice.agent, model: choice.model, effort: effort)) } }
                        )) {
                            Text(effort.capitalized)
                        }
                    }
                }
            }
        }
        .help(help)
    }

    @ViewBuilder
    private func section(for agent: ChatAgent) -> some View {
        let list = models[agent] ?? []
        let move = switching[agent]
        Section(move?.hasSession == true ? "\(agent.title) •" : agent.title) {
            if leavesToDevice {
                unnamedRow(agent: agent, ModelChoice.deviceChoice, "Its project's model, or the last one picked there")
            } else if list.isEmpty {
                unnamedRow(agent: agent, ModelChoice.cliDefault, "The CLI didn't list its models")
            }
            if !list.isEmpty {
                ForEach(list.filter { !$0.more }, id: \.id) { row(agent: agent, model: $0) }
                let more = list.filter(\.more)
                if !more.isEmpty {
                    Menu("More") {
                        ForEach(more, id: \.id) { row(agent: agent, model: $0) }
                    }
                }
            }
        }
    }

    private func unnamedRow(agent: ChatAgent, _ title: String, _ note: String) -> some View {
        Toggle(isOn: Binding(
            get: { choice.agent == agent && choice.model.isEmpty },
            set: { if $0 { choose(ModelChoice(agent: agent, model: "", effort: "")) } }
        )) {
            Text(title)
            Text(note)
        }
        .help(switching[agent]?.tooltip ?? "")
    }

    private func row(agent: ChatAgent, model: ChatModel) -> some View {
        Toggle(isOn: Binding(
            get: { choice.agent == agent && choice.model == model.id },
            set: { picked in
                guard picked else { return }
                let base = choice.agent == agent ? choice : ModelChoice(agent: agent, model: "", effort: "")
                choose(base.with(model: model))
            }
        )) {
            Text(model.name)
            if !model.description.isEmpty { Text(model.description) }
        }
        .help(switching[agent]?.tooltip ?? "")
    }

    private var help: String {
        if retired {
            let gone = "\(choice.agent.shortTitle) no longer offers \(choice.model)."
            return reachable
                ? "\(gone) Pick another model to send."
                : "\(gone) Its device is offline; your next message runs on the default model."
        }
        if pending { return "\(title): applies from the next message" }
        return "\(title): the agent, model and effort for this chat"
    }
}
