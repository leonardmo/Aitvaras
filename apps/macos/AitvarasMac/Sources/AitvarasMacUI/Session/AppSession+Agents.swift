import AitvarasCore
import AppKit
import Foundation

/// The agents set up on each device, and who may use it (#344, D35).
extension AppSession {
    /// The accounts set up on `place`; `nil` while it isn't known.
    func accounts(on place: Place) -> [AgentAccount]? {
        switch place {
        case .mac: agents?.accounts
        case .device(let id): device(id)?.details?.accounts
        }
    }

    /// Every CLI on `place`, installed or not.
    func clis(on place: Place) -> [CliRow] {
        switch place {
        case .mac: agents?.clis ?? []
        case .device(let id): device(id)?.details?.clis ?? []
        }
    }

    /// The Pi that comes with Aitvaras on `place`; `nil` while it isn't
    /// known, or for a version from before it came along.
    func pi(on place: Place) -> BundledPi? {
        switch place {
        case .mac: agents?.pi
        case .device(let id): device(id)?.details?.pi
        }
    }

    /// The agents a chat on `place` can use, next to local models: all of
    /// them until it's known.
    func agents(on place: Place) -> [ChatAgent] {
        if onlyLocalModels(on: place) { return [] }
        guard let accounts = accounts(on: place), !accounts.isEmpty else { return ChatAgent.all }
        return ChatAgent.all.filter { agent in accounts.contains { $0.agent == agent } }
    }

    /// Online devices that don't let this Mac use them (D35).
    var blockedDevices: [PairedDevice] {
        devices.filter { $0.isOnline && $0.isBlocked }
    }

    /// Nothing can run where new chats in `project` could: no agent is set
    /// up there, and no local model. Unknown counts as set up.
    func needsAgent(for project: String?) -> Bool {
        places(for: project).allSatisfy(needsAgent(on:))
    }

    /// Only local models can run a chat on `place`: Pi is there, but no agent
    /// is set up. Never an agent nobody set up, also while no server answers.
    func onlyLocalModels(on place: Place) -> Bool {
        LocalModels.only(accounts: accounts(on: place), pi: pi(on: place))
    }

    func needsAgent(on place: Place) -> Bool {
        guard accounts(on: place)?.isEmpty == true else { return false }
        return !(runsLocalModels(on: place) && LocalModels.mayRun(on: modelServers(on: place)))
    }

    /// Adds an account of `agent` on `place` and starts its sign-in.
    func addAgent(_ agent: ChatAgent, name: String, on place: Place) async -> Bool {
        guard let target = target(place) else { return false }
        let before = Set((accounts(on: place) ?? []).map(\.id))
        do {
            try await target.addAgent(agent, name: name)
        } catch {
            lastError = Self.describe(error)
            return false
        }
        // Its row says whether it is signed in already.
        for _ in 0..<100 {
            if let added = accounts(on: place)?.first(where: { !before.contains($0.id) }),
                added.state != .unknown || added.problem != nil
            {
                if added.state == .signedOut, let cli = agent.signIn {
                    signIn(cli, account: added.id, on: place)
                }
                break
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return true
    }

    /// Asks the CLIs on `place` again after a check that couldn't tell.
    func checkSignIns(on place: Place) {
        guard let target = target(place) else { return }
        run(target) { try await $0.checkSignIns() }
    }

    func renameAgent(_ account: AgentAccount, to name: String, on place: Place) {
        guard let target = target(place) else { return }
        let id = account.id
        run(target) { try await $0.renameAgent(id, name: name) }
    }

    func removeAgent(_ account: AgentAccount, on place: Place) {
        guard let target = target(place) else { return }
        let id = account.id
        run(target) { try await $0.removeAgent(id) }
    }

    /// Add Agent… on `place`'s page.
    func showAddAgent(on place: Place) {
        showDevice(place)
        addingAgent = AddAgentRequest(place: place)
    }

    func showDevice(_ place: Place) {
        settings.location = place.deviceId.map { .device($0) } ?? .thisMac
        select(.settings)
    }

    /// Lets `row` use `place`, after the system's user check, or no longer.
    func setAccess(_ row: AccessRow, allowed: Bool, on place: Place) async {
        guard let target = target(place) else { return }
        if allowed {
            let who = row.device == deviceId ? "this Mac" : "“\(row.name)”"
            guard await confirmed("let \(who) use \(place == .mac ? "this Mac" : "“\(name(of: place))”")") else { return }
        }
        do {
            try await target.setAccess(device: row.device, allowed: allowed)
        } catch {
            lastError = Self.describe(error)
        }
    }
}

extension ChatAgent {
    /// How chats and accounts name it; also the id of its first account.
    var backend: String {
        switch self {
        case .claudeCode: "claude"
        case .codex: "codex"
        case .pi: "pi"
        }
    }

    /// Its maker's own instructions.
    var installGuide: URL {
        switch self {
        case .claudeCode: URL(string: "https://code.claude.com/docs/en/setup")!
        case .codex: URL(string: "https://developers.openai.com/codex/cli")!
        case .pi: URL(string: "https://github.com/earendil-works/pi")!
        }
    }

    /// None for Pi: it has no accounts.
    var signIn: SignInCli? {
        switch self {
        case .claudeCode: .claudeCode
        case .codex: .codex
        case .pi: nil
        }
    }
}

extension SignInCli {
    /// The agent it signs in; none for GitHub.
    var agent: ChatAgent? {
        switch self {
        case .claudeCode: .claudeCode
        case .codex: .codex
        case .gitHub: nil
        }
    }
}

/// Hands the core's agents view to the main actor, in order.
final class AgentsFeed: AgentsListener {
    private let stream: AsyncStream<AgentsView>.Continuation

    init(_ apply: @escaping @MainActor (AgentsView) -> Void) {
        let (values, stream) = AsyncStream<AgentsView>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        Task { @MainActor in
            for await view in values { apply(view) }
        }
    }

    deinit { stream.finish() }

    func onAgents(agents: AgentsView) { stream.yield(agents) }
}
