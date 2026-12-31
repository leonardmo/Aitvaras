import AitvarasCore
import Foundation

/// The models of the servers on the device that runs a chat, for its Model
/// chip (composer.md, "Local models"). Only where Pi came with Aitvaras.
struct LocalModels {
    /// `nil` while the device didn't say yet.
    var servers: [ModelServerRow]?
    /// The glyph of a model that counts as local: a server's own when the
    /// chat runs on one (agent-identity.md).
    var symbol = "cpu"
    /// Keeps `servers` current as long as it runs.
    var watch: @MainActor () async -> Void = {}
    /// Opens the device's page, where servers are added.
    var addServer: @MainActor () -> Void = {}

    func model(_ choice: String) -> LocalModel { localModel(choice: choice, servers: servers) }

    /// Some model here can run a chat.
    static func any(in servers: [ModelServerRow]?) -> Bool {
        servers?.contains { $0.models.contains { $0.unusable == nil } } == true
    }

    /// Whether a chat may run on one of them: also while the servers aren't
    /// known, or one of them doesn't answer now.
    static func mayRun(on servers: [ModelServerRow]?) -> Bool {
        guard let servers else { return true }
        return any(in: servers) || servers.contains { $0.checking || $0.problem != nil }
    }

    /// Only local models can run a chat there: Pi is there, but no agent is
    /// set up. Not while that isn't known.
    static func only(accounts: [AgentAccount]?, pi: BundledPi?) -> Bool {
        pi?.found == true && accounts?.isEmpty == true
    }

    /// Whether a new chat runs on a local model of a device, whose choice so
    /// far is `agent`, by default. One from `elsewhere`
    /// goes to the device's own agent where no local model can run it.
    static func runs(
        _ agent: ChatAgent, elsewhere: Bool, accounts: [AgentAccount]?, pi: BundledPi?,
        servers: [ModelServerRow]?
    ) -> Bool {
        if only(accounts: accounts, pi: pi) { return true }
        guard agent == .pi else { return false }
        // Nothing known of the device yet is no reason to change it either.
        if accounts == nil, pi == nil { return true }
        return pi?.found == true && (!elsewhere || mayRun(on: servers))
    }

    /// Below the server's name when it lists no models.
    static func note(_ server: ModelServerRow) -> String? {
        if server.checking { return "Checking…" }
        if server.problem != nil { return "Can't be reached" }
        return server.models.isEmpty ? "No models" : nil
    }

    /// Under a model's name: why no chat can run on it, or that its size has
    /// to be found out, and what to do. An older device says only why.
    static func note(_ model: ServerModel) -> String? { model.note ?? model.unusable }

    /// What a row ends in: how the model stands, where nothing is under it.
    static func ending(_ model: ServerModel) -> String {
        if note(model) != nil { return "" }
        if model.running == false { return "Not running" }
        // Servers are given powers of two: 32768 is "32k" to everyone.
        return model.contextTokens.map { $0 % 1024 == 0 && $0 < 1 << 20 ? "\($0 / 1024)k" : ContextSizes.text($0) } ?? ""
    }
}

extension ServerModel: Identifiable {}

extension ModelServerRow: Identifiable {}

extension ChatAgent {
    /// The agent of a stored choice; an unknown one is the default.
    init(kind: String) {
        self = switch kind {
        case "codex": .codex
        case "pi": .pi
        default: .claudeCode
        }
    }
}

extension AppSession {
    /// The model servers on `place`; `nil` while they aren't known.
    func modelServers(on place: Place) -> [ModelServerRow]? {
        switch place {
        case .mac: macModelServers
        case .device(let id): device(id)?.details?.modelServers
        }
    }

    /// Local models can run on `place`.
    func runsLocalModels(on place: Place) -> Bool { pi(on: place)?.found == true }

    /// What the Model chip of a chat on `place` offers besides the agents.
    func localModels(on place: Place) -> LocalModels? {
        guard runsLocalModels(on: place) else { return nil }
        let server = place.deviceId.flatMap(device).map { $0.symbol == "server.rack" } ?? false
        return LocalModels(
            servers: modelServers(on: place), symbol: server ? "server.rack" : "cpu",
            watch: { [weak self] in await self?.watchModelServers(on: place) },
            addServer: { [weak self] in self?.showDevice(place) })
    }

    /// Asks this Mac's servers again every few seconds until it is
    /// cancelled. A paired device does so for its own page.
    func watchModelServers(on place: Place) async {
        guard place == .mac else { return }
        let subscription = core.subscribeModelServers(listener: ModelServersFeed { [weak self] in
            self?.macModelServers = $0
        })
        while !Task.isCancelled { try? await Task.sleep(for: .seconds(3600)) }
        await subscription.close()
    }

    /// Adds a server there. Returns what is wrong, for the sheet.
    func addModelServer(_ address: String, name: String, on place: Place) async -> String? {
        guard let target = target(place) else { return "\(self.name(of: place)) isn't connected." }
        do {
            try await target.addModelServer(name: name, address: address)
            return nil
        } catch {
            return Self.describe(error)
        }
    }

    func removeModelServer(_ server: ModelServerRow, on place: Place) {
        change(place) { try await $0.removeModelServer(server.id) }
    }

    /// The user's word that the server is their own machine, as its row
    /// showed it.
    func confirmModelServer(_ server: ModelServerRow, on place: Place) {
        guard let shown = server.confirmable else { return }
        change(place) { try await $0.confirmModelServer(server.id, shown: shown) }
    }

    func unconfirmModelServer(_ server: ModelServerRow, on place: Place) {
        change(place) { try await $0.unconfirmModelServer(server.id) }
    }

    private func change(_ place: Place, _ work: @escaping @Sendable (ChatTarget) async throws -> Void) {
        guard let target = target(place) else { return }
        run(target, work)
    }
}

extension ChatTarget {
    func addModelServer(name: String, address: String) async throws {
        switch self {
        case .mac(let c): try await c.addModelServer(name: name, address: address)
        case .device(let r): try await r.addModelServer(name: name, address: address)
        }
    }

    func removeModelServer(_ id: String) async throws {
        switch self {
        case .mac(let c): try await c.removeModelServer(serverId: id)
        case .device(let r): try await r.removeModelServer(serverId: id)
        }
    }

    func confirmModelServer(_ id: String, shown: String) async throws {
        switch self {
        case .mac(let c): try await c.confirmModelServer(serverId: id, shown: shown)
        case .device(let r): try await r.confirmModelServer(serverId: id, shown: shown)
        }
    }

    func unconfirmModelServer(_ id: String) async throws {
        switch self {
        case .mac(let c): try await c.unconfirmModelServer(serverId: id)
        case .device(let r): try await r.unconfirmModelServer(serverId: id)
        }
    }
}

/// Hands the core's list to the main actor, in order.
final class ModelServersFeed: ModelServersListener {
    private let stream: AsyncStream<[ModelServerRow]>.Continuation

    init(_ apply: @escaping @MainActor ([ModelServerRow]) -> Void) {
        let (values, stream) = AsyncStream<[ModelServerRow]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        Task { @MainActor in
            for await rows in values { apply(rows) }
        }
    }

    deinit { stream.finish() }

    func onModelServers(servers: [ModelServerRow]) { stream.yield(servers) }
}

/// Where and on what the user wants a chat that isn't started yet. It is
/// kept with the draft and changes only by what the user does: what they wrote
/// for a local model must not reach a cloud agent because a device dropped out
/// or a view went away.
struct NewChatPick: Equatable {
    /// The device; `nil` follows the project's "New chats run on".
    private(set) var place: Place?
    /// The agent, model and effort; `nil` follows the default.
    private(set) var choice: ModelChoice?
    /// The device `choice` was made for.
    private(set) var madeFor: Place?

    /// The user picked a model for a chat on `place`, which is the device they
    /// saw it on.
    mutating func pick(_ choice: ModelChoice, on place: Place) {
        (self.choice, madeFor, self.place) = (choice, place, place)
    }

    mutating func choose(_ place: Place) { self.place = place }

    /// The chat would run on `place` now. Only where the user chose that
    /// device does it get a choice of its own: each has its own models. A
    /// local model stays one where the device `runsLocal`.
    mutating func arrive(on place: Place, runsLocal: Bool) {
        guard place == self.place, let choice, madeFor != place else { return }
        if choice.agent == .pi, !runsLocal {
            (self.choice, madeFor) = (nil, nil)
        } else {
            self.choice = ModelChoice(agent: choice.agent, model: "", effort: "", account: choice.account)
            madeFor = place
        }
    }
}

/// As the core keeps it with the draft.
extension NewChatPick {
    init(_ stored: DraftPick) {
        place = stored.device.map(Place.init)
        choice = stored.choice.map {
            ModelChoice(agent: $0.agent, model: $0.model, effort: $0.effort, account: $0.account)
        }
        madeFor = stored.choice.map { Place($0.madeFor) }
    }

    /// With the chosen `mode`; `nil` while nothing is chosen at all.
    func stored(mode: ChatMode?) -> DraftPick? {
        guard self != NewChatPick() || mode != nil else { return nil }
        return DraftPick(
            device: place?.draftDevice,
            choice: choice.map {
                DraftChoice(
                    agent: $0.agent, account: $0.account, model: $0.model, effort: $0.effort,
                    madeFor: (madeFor ?? .mac).draftDevice)
            },
            mode: mode)
    }
}

extension Place {
    fileprivate init(_ stored: DraftDevice) {
        self = switch stored {
        case .thisDevice: .mac
        case .paired(let id): .device(id)
        }
    }

    fileprivate var draftDevice: DraftDevice {
        switch self {
        case .mac: .thisDevice
        case .device(let id): .paired(id: id)
        }
    }
}

extension AppSession {
    /// Whether a new chat whose agent so far is `agent` runs on a local model.
    private func runsLocally(_ agent: ChatAgent, on place: Place) -> Bool {
        LocalModels.runs(
            agent, elsewhere: place != .mac, accounts: accounts(on: place), pi: pi(on: place),
            servers: modelServers(on: place))
    }

    /// Where a new chat in `project` runs: on the device the user picked, also
    /// while it can't, else on the project's default.
    func newChatPlace(_ pick: NewChatPick, in project: String?) -> Place {
        pick.place ?? defaultPlace(for: project)
    }

    /// Why the new chat can't start on the device the user picked, or on the
    /// one that keeps the project's files. It waits for it then: another
    /// device could have another agent.
    func newChatProblem(_ pick: NewChatPick, in project: String?) -> String? {
        let place = newChatPlace(pick, in: project)
        let name = name(of: place)
        if let id = place.deviceId {
            guard let device = device(id), device.isOnline else { return "\(name) can't be reached now." }
            if device.isBlocked { return "\(name) doesn't let this Mac run chats yet." }
        }
        if places(for: project).contains(place) { return nil }
        return "\(name) has no folder for this project."
    }

    /// That, and what the user can do about it.
    func newChatNotice(_ pick: NewChatPick, in project: String?) -> String? {
        guard let problem = newChatProblem(pick, in: project) else { return nil }
        let place = newChatPlace(pick, in: project)
        let others = places(for: project).contains { $0 != place }
        return problem + (others ? " The message waits; you can also choose another device." : " The message waits.")
    }

    /// Whether it's certain where and on what the new chat runs. A default
    /// that isn't read yet may be a local model.
    func canStartNewChat(_ pick: NewChatPick, in project: String?) -> Bool {
        newChatProblem(pick, in: project) == nil && (pick.choice != nil || newChatDefault(for: project) != nil)
    }

    /// The user's choice of a device takes effect once the chat runs there.
    func settle(_ pick: inout NewChatPick, on place: Place) {
        let local = LocalModels.runs(
            .pi, elsewhere: true, accounts: accounts(on: place), pi: pi(on: place), servers: modelServers(on: place))
        pick.arrive(on: place, runsLocal: local)
    }

    func newChoice(_ pick: NewChatPick, in project: String?, on place: Place) -> ModelChoice {
        newChoice(pick, standard: newChatDefault(for: project, on: place), on: place)
    }

    /// A new chat's agent, model and effort on `place`: the user's pick, else
    /// `standard`, this Mac's default for the project.
    func newChoice(_ pick: NewChatPick, standard: ModelChoice?, on place: Place) -> ModelChoice {
        // Also where it can't run now, which the chip says: never another one
        // in its place.
        if let choice = pick.choice, choice.agent == .pi { return choice }
        let agent = pick.choice?.agent ?? standard?.agent ?? .claudeCode
        if runsLocally(agent, on: place) {
            // A default belongs to the device whose server has the model.
            if place == .mac, let standard, standard.agent == .pi,
                standard.model.isEmpty || localModel(choice: standard.model, servers: macModelServers).state != .gone
            { return standard }
            return ModelChoice(agent: .pi, model: "", effort: "")
        }
        // Only what the device that runs it has.
        let options = AgentOption.all(
            agents(on: place), accounts: accounts(on: place) ?? [], models: agentModels(on: place))
        let account = pick.choice.map(\.account) ?? standard?.account
        let option = AgentOption.start(agent, account: account, in: options)
        return .forNewChat(
            agent: option?.agent ?? agent, account: option?.account,
            picked: pick.choice.flatMap { $0.model.isEmpty ? nil : $0 },
            projectDefault: standard, here: place == .mac, in: option?.models ?? [])
    }
}
