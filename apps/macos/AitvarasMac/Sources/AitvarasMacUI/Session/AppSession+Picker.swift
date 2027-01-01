import AitvarasCore
import Foundation

/// What the Model picker shows beside the agents of a device.
extension AppSession {
    /// Each account's limits there, by its id.
    func usageReadings(on place: Place) -> [String: [UsageReading]] {
        let now = Date()
        var out: [String: [UsageReading]] = [:]
        for option in AgentOption.all(ChatAgent.all, accounts: accounts(on: place) ?? [], models: [:]) {
            out[option.id] = usage(of: option.agent, account: option.account, on: place)
                .map { UsageReading.capsule($0, now: now) }
        }
        return out
    }

    /// Accounts that `place` says are signed out or whose CLI is missing.
    func agentProblems(on place: Place) -> [String: String] {
        var out: [String: String] = [:]
        for account in accounts(on: place) ?? [] { out[account.id] = ChatAgent.problem(account.state) }
        return out
    }

    func contextSizes(on place: Place) -> [ChatAgent: [String: UInt64]] {
        var out: [ChatAgent: [String: UInt64]] = [:]
        for option in AgentOption.all(ChatAgent.all, accounts: accounts(on: place) ?? [], models: agentModels(on: place)) {
            for model in option.models {
                out[option.agent, default: [:]][model.id] = contextSizes.size(of: model.id, agent: option.agent)
            }
        }
        return out
    }

    /// What this Mac knows of the device a subchat may start on.
    func startOffer(on device: String) -> StartOffer {
        let place: Place = device == "local" ? .mac : self.place(ofDevice: device)
        return StartOffer(
            accounts: accounts(on: place) ?? [], models: agentModels(on: place), usage: usageReadings(on: place),
            problems: agentProblems(on: place), sizes: contextSizes(on: place), local: localModels(on: place))
    }
}

/// The composer's picker for a subchat that waits for Start: what its device
/// says about its agents, cut down to what the core offers for this one
/// (transcript-and-cards.md, "Subchats").
struct StartOffer {
    var accounts: [AgentAccount] = []
    var models: [ChatAgent: [ChatModel]] = [:]
    /// By the account's id.
    var usage: [String: [UsageReading]] = [:]
    var problems: [String: String] = [:]
    var sizes: [ChatAgent: [String: UInt64]] = [:]
    var local: LocalModels?

    /// The account `choice` runs on: an older device takes the agent's
    /// first one.
    func account(of choice: WorkerChoice) -> String {
        choice.account ?? accounts.first { $0.agent == choice.agent }?.id ?? choice.agent.backend
    }

    /// The models of that account, by their names.
    func models(of choice: WorkerChoice) -> [ChatModel] {
        let id = account(of: choice)
        return accounts.first { $0.id == id }?.models ?? models[choice.agent] ?? []
    }

    /// Only the agents, accounts, models and efforts of `choices`, which are
    /// one device's. A model it didn't tell this Mac about goes by its id, an
    /// account by the name on its choice.
    func limited(to choices: [WorkerChoice]) -> StartOffer {
        var out = self
        out.accounts = []
        out.models = [:]
        for agent in ChatAgent.all {
            let own = choices.filter { $0.agent == agent }
            guard !own.isEmpty else { continue }
            var seen: Set<String> = []
            for first in own where seen.insert(account(of: first)).inserted {
                let id = account(of: first)
                let known = accounts.first { $0.id == id }
                let models = Self.models(
                    known?.models ?? self.models[agent] ?? [], of: own.filter { account(of: $0) == id })
                if out.models[agent] == nil { out.models[agent] = models }
                if var known {
                    known.models = models
                    out.accounts.append(known)
                } else if let id = first.account {
                    out.accounts.append(AgentAccount(
                        id: id, agent: agent, title: agent.title + (first.accountName.map { " (\($0))" } ?? ""),
                        name: first.accountName ?? "", state: .unknown, problem: nil, version: nil, models: models,
                        modelsProblem: nil))
                }
            }
        }
        let own = choices.filter { $0.agent == .pi }
        out.local = own.isEmpty ? nil : local ?? LocalModels()
        if var servers = out.local?.servers {
            for at in servers.indices {
                servers[at].models.removeAll { model in !own.contains { $0.model == model.choice } }
            }
            out.local?.servers = servers.filter { !$0.models.isEmpty }
        }
        return out
    }

    var agents: [ChatAgent] { ChatAgent.all.filter { models[$0] != nil } }

    private static func models(_ known: [ChatModel], of choices: [WorkerChoice]) -> [ChatModel] {
        func efforts(_ model: String) -> [String] {
            var seen: Set<String> = []
            return choices.filter { $0.model == model && !$0.effort.isEmpty && seen.insert($0.effort).inserted }.map(\.effort)
        }
        let offered = known.filter { model in choices.contains { $0.model == model.id } }.map { model in
            var model = model
            let own = efforts(model.id)
            model.efforts = model.efforts.filter(own.contains)
            return model
        }
        var seen = Set(offered.map(\.id) + [""])
        return offered + choices.filter { seen.insert($0.model).inserted }.map {
            ChatModel(
                id: $0.model, name: $0.model, description: "", efforts: efforts($0.model), defaultEffort: nil, isDefault: false,
                more: false)
        }
    }
}
