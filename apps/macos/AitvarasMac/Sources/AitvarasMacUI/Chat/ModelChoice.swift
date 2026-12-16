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
    /// when the user picks no model, so the chip names none then: what it
    /// shows is what runs (#282).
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

    /// The chip's words: agent, model and effort, the parts that are set.
    func title(in models: [ChatModel]) -> String {
        let name = models.first { $0.id == model }?.name ?? (model.isEmpty ? "Default model" : model)
        return [agent.shortTitle, name, effort.isEmpty ? nil : effort.capitalized]
            .compactMap { $0 }
            .joined(separator: " · ")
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
/// `agents` lists the agents it may switch to; a running chat keeps its
/// own until switching mid-chat exists.
struct ModelChip: View {
    let choice: ModelChoice
    let models: [ChatAgent: [ChatModel]]
    let agents: [ChatAgent]
    /// A change waits for the next turn.
    var pending = false
    /// The chat's device can take a change now.
    var reachable = true
    let choose: (ModelChoice) -> Void

    private var current: [ChatModel] { models[choice.agent] ?? [] }
    private var retired: Bool { choice.isRetired(in: current) }

    var body: some View {
        ChipMenu(
            text: retired ? "\(choice.model) is retired" : choice.title(in: current),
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
        Section(agent == .codex ? "Codex" : "Claude Code") {
            if list.isEmpty {
                Toggle(isOn: Binding(
                    get: { choice.agent == agent },
                    set: { if $0 { choose(ModelChoice(agent: agent, model: "", effort: "")) } }
                )) {
                    Text("Default model")
                    Text("The CLI didn't list its models")
                }
            } else {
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
    }

    private var help: String {
        if retired {
            let gone = "\(choice.agent.shortTitle) no longer offers \(choice.model)."
            return reachable
                ? "\(gone) Pick another model to send."
                : "\(gone) Its device is offline; your next message runs on the default model."
        }
        if pending { return "\(choice.title(in: current)): applies from the next message" }
        return "\(choice.title(in: current)): the agent, model and effort for this chat"
    }
}
