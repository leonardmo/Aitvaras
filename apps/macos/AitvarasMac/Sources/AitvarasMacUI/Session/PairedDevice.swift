import AitvarasCore
import Foundation
import Observation

/// Which device runs a chat or holds a folder: this Mac or a paired one.
public enum Place: Hashable, Sendable {
    case mac
    case device(String)

    public var deviceId: String? {
        if case .device(let id) = self { id } else { nil }
    }
}

/// How much of a paired device this Mac sees now.
enum DeviceReach: Equatable {
    /// Online, and it lets this Mac in: what it shows here is current.
    case current
    /// Online, but it says this Mac may not use it (D35). It ended this
    /// Mac's screens when it said so, so its rows here are the last ones
    /// it sent, as an offline device's (#464).
    case notAllowed
    case offline

    init(link: DeviceLink, mayUse: Bool?) {
        self = link != .online ? .offline : mayUse == false ? .notAllowed : .current
    }

    /// The waiting cards to show of the ones a device sent last. None of a
    /// device that doesn't let this Mac in, online or not: they can't be
    /// answered from here, and nothing says whether they still wait.
    static func waiting(_ cards: [ApprovalCardView], mayUse: Bool?) -> [ApprovalCardView] {
        mayUse == false ? [] : cards
    }
}

/// A paired device as the window sees it: its row in the Devices list and,
/// over the mesh, its projects (with its own folders), chats, approval
/// cards and its own page (status, agent CLIs, sign-ins). The same view
/// models as this Mac's (D6); the device runs the chats, this Mac only
/// shows them and sends actions.
@MainActor
@Observable
public final class PairedDevice {
    public let id: String
    public private(set) var row: DeviceRow
    public let projects = KeyedList<ProjectsPatch>()
    public let chats = KeyedList<ChatsPatch>()
    public let approvals = KeyedList<ApprovalsPatch>()
    /// Its own settings, for its page in Settings (#232).
    public let settings = KeyedList<SettingsPatch>()
    /// What waits there and what arrived there, if this Mac may use it.
    public let files = DeviceFiles()
    /// Its own page, once it sent one.
    public private(set) var details: DeviceDetails?
    /// The approval card each sign-in this Mac started waits on.
    public private(set) var loginCards: [String: String] = [:]
    /// The browser callbacks this Mac relays for this device's sign-ins.
    public private(set) var relays = SignInRelays()
    /// The models its agent CLIs offer, from its last status report,
    /// checked by the core (#282). Empty for an agent that listed none.
    public private(set) var agentModels: [ChatAgent: [ChatModel]] = [:]
    /// Per agent, why it can't offer a model another device has (#637).
    public private(set) var modelNotes: [ChatAgent: [String]] = [:]

    /// What the user runs there from its chats (D43).
    let commands: Commands
    @ObservationIgnored let remote: RemoteCore
    /// Runs after its chats, approval cards or page changed.
    @ObservationIgnored var onChange: () -> Void = {}
    /// Runs when its chat list says something new.
    @ObservationIgnored var onNews: (ChatNews) -> Void = { _ in }
    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []

    init(row: DeviceRow, remote: RemoteCore, report: @escaping @MainActor (Error) -> Void) {
        id = row.id
        self.row = row
        self.remote = remote
        commands = Commands(core: remote, device: row.name, report: report)
        commands.follow(device: row.name, reach: reach)
        subscriptions.append(remote.subscribeCommands(listener: PatchFeed<CommandRow> { [weak self] in
            self?.commands.show($0)
        }))
        subscriptions.append(remote.subscribeProjects(listener: PatchFeed<ProjectsPatch> { [weak self] in
            self?.projects.apply($0)
        }))
        subscriptions.append(remote.subscribeChats(listener: PatchFeed<ChatsPatch> { [weak self] in
            guard let self else { return }
            let before = chats.hasLoaded ? chats.rows : nil
            chats.apply($0)
            onChange()
            onNews(before.map { ChatNews.between($0, self.chats.rows) } ?? .standing(chats.rows))
        }))
        subscriptions.append(remote.subscribeApprovals(listener: PatchFeed<ApprovalsPatch> { [weak self] in
            self?.approvals.apply($0)
            self?.onChange()
        }))
        subscriptions.append(remote.subscribeSettings(listener: PatchFeed<SettingsPatch> { [weak self] in
            self?.settings.apply($0)
        }))
        subscriptions.append(remote.subscribeFiles(listener: PatchFeed<FilesPatch> { [weak self] in
            self?.files.apply($0)
        }))
        subscriptions.append(remote.subscribeDevice(listener: PatchFeed<DevicePatch> { [weak self] patches in
            guard let self else { return }
            for case .reset(let details) in patches {
                self.details = details
                self.relays.keep(only: details.logins)
            }
            self.commands.follow(device: self.name, reach: self.reach)
            self.onChange()
        }))
        refreshModels()
    }

    /// Reads its models again from the core, which keeps the device's last
    /// report.
    func refreshModels() {
        var fresh: [ChatAgent: [ChatModel]] = [:]
        for agent in ChatAgent.all { fresh[agent] = remote.agentModels(agent: agent) }
        if fresh != agentModels { agentModels = fresh }
        Task {
            var notes: [ChatAgent: [String]] = [:]
            for agent in ChatAgent.all {
                notes[agent] = (try? await remote.modelUpdateNotes(agent: agent)) ?? []
            }
            if notes != modelNotes { modelNotes = notes }
        }
    }

    public var name: String { row.name }
    public var isOnline: Bool { row.link == .online }
    /// This Mac may run chats there now (D35).
    var takesChats: Bool { isOnline && !isBlocked }
    var reach: DeviceReach { DeviceReach(link: row.link, mayUse: row.mayUse ?? details?.mayUse) }
    /// Its chats and cards here are what it shows now, not what it sent last.
    var isCurrent: Bool { reach == .current }
    /// Why this Mac sees nothing new of it, while it doesn't.
    var awayNote: String? { row.awayNote(reach) }
    /// Its waiting cards, as far as this Mac may see them.
    public var waitingCards: [ApprovalCardView] {
        DeviceReach.waiting(approvals.rows, mayUse: row.mayUse ?? details?.mayUse)
    }
    /// It says that this Mac may not use it. Its page can say so a moment
    /// before its row does.
    var isBlocked: Bool { (row.mayUse ?? details?.mayUse) == false }
    /// "Running 2 chats", as far as this Mac sees it now.
    var running: String? {
        let count = isCurrent ? chats.rows.count { $0.state == .running && !$0.archived } : 0
        return count == 0 ? nil : count == 1 ? "Running 1 chat" : "Running \(count) chats"
    }
    /// Its icon: a server has no screen.
    var symbol: String { row.hasScreen == true ? "laptopcomputer" : "server.rack" }

    func update(_ row: DeviceRow) {
        if row != self.row { self.row = row }
        commands.follow(device: row.name, reach: reach)
        refreshModels()
    }

    /// This device's folder for `project`, if one was chosen there.
    public func folder(for project: String) -> String? {
        projects.rows.first { $0.id == project }?.folder
    }

    /// Changes one of its own settings; it passes that device's policy.
    func setSetting(_ id: String, _ json: String?) async throws {
        try await remote.setSetting(settingId: id, valueJson: json)
    }

    func remember(login: LoginRequest) {
        loginCards[login.login] = login.card
    }

    func markRelaying(_ login: String) { relays.started(login) }
    func markRelayed(_ login: String) { relays.listening(login) }
    func markRelayProblem(_ login: String, _ message: String) { relays.failed(login, message) }

    /// The approval card a sign-in waits on, while it waits.
    public func card(forLogin login: String) -> ApprovalCardView? {
        guard let card = loginCards[login] else { return nil }
        return waitingCards.first { $0.id == card }
    }

    func close() async {
        for subscription in subscriptions { await subscription.close() }
        subscriptions = []
    }
}

/// The core that runs a chat's actions: this Mac's or a paired device's.
/// Both have the same calls; this picks one without the views knowing.
enum ChatTarget: @unchecked Sendable {
    case mac(AitvarasCore)
    case device(RemoteCore)

    func startChat(
        project: String, agent: ChatAgent, text: String, mode: ChatMode?, worktree: Bool = false,
        attachments: [String] = [], model: String? = nil, effort: String? = nil, account: String? = nil,
        parent: String? = nil
    ) async throws -> String {
        if let parent {
            return try await startSubchat(
                of: parent, project: project, agent: agent, text: text, mode: mode, worktree: worktree,
                attachments: attachments, model: model, effort: effort, account: account)
        }
        switch self {
        // The model comes from the lists of the device that runs the chat,
        // which checks it again against its own.
        case .mac(let c):
            return try await c.startChatWith(
                projectId: project, agent: agent, text: text, mode: mode, worktree: worktree, attachments: attachments,
                model: model, effort: effort, account: account)
        case .device(let r):
            return try await r.startChatWith(
                projectId: project, agent: agent, text: text, mode: mode, model: model, effort: effort,
                account: account, worktree: worktree, attachments: attachments)
        }
    }

    private func startSubchat(
        of parent: String, project: String, agent: ChatAgent, text: String, mode: ChatMode?, worktree: Bool,
        attachments: [String], model: String?, effort: String?, account: String?
    ) async throws -> String {
        switch self {
        case .mac(let c):
            return try await c.startSubchat(
                parentId: parent, projectId: project, agent: agent, text: text, mode: mode, worktree: worktree,
                attachments: attachments, model: model, effort: effort, account: account)
        case .device(let r):
            return try await r.startSubchat(
                parentId: parent, projectId: project, agent: agent, text: text, mode: mode, worktree: worktree,
                attachments: attachments, model: model, effort: effort, account: account)
        }
    }

    /// Stops the chat and its subchats; the names of the devices that
    /// couldn't be reached.
    func stopAll(chat: String) async throws -> [String] {
        switch self {
        case .mac(let c): try await c.stopAll(chatId: chat)
        case .device(let r): try await r.stopAll(chatId: chat)
        }
    }

    func decideStart(of card: WorkerCard, _ edit: WorkerEdit?) async throws {
        switch self {
        case .mac(let c): try await c.decideWorker(creator: card.creator, id: card.id, edit: edit)
        case .device(let r): try await r.decideWorker(creator: card.creator, id: card.id, edit: edit)
        }
    }

    /// The servers the chat's project lists in its `.mcp.json`, on the
    /// device that runs the chat: the file and its commands are there.
    func listedServers(chat: String) async throws -> [String] {
        switch self {
        case .mac(let c): try await c.listedServers(chat: chat)
        case .device(let r): try await r.listedServers(chat: chat)
        }
    }

    func answerListedServers(chat: String, review: Bool) async throws {
        switch self {
        case .mac(let c): _ = try await c.answerListedServers(chat: chat, review: review)
        case .device(let r): try await r.answerListedServers(chat: chat, review: review)
        }
    }

    /// The card for a chat whose CLI is outdated there (#637).
    func outdated(_ agent: ChatAgent) async throws -> OutdatedAgent? {
        switch self {
        case .mac(let c): try await c.outdatedAgent(agent: agent)
        case .device(let r): try await r.outdatedAgent(agent: agent)
        }
    }

    func hideOutdated(_ agent: ChatAgent, version: String) async throws {
        switch self {
        case .mac(let c): try await c.hideOutdatedAgent(agent: agent, version: version)
        case .device(let r): try await r.hideOutdatedAgent(agent: agent, version: version)
        }
    }

    /// The chat stays on its model's version (#637).
    func keepModel(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.keepChatModel(chatId: chat)
        case .device(let r): try await r.keepChatModel(chatId: chat)
        }
    }

    func setAgent(chat: String, agent: ChatAgent, model: String, effort: String, account: String?) async throws {
        switch self {
        case .mac(let c):
            try await c.setChatAgent(chatId: chat, agent: agent, model: model, effort: effort, account: account)
        case .device(let r):
            try await r.setChatAgent(chatId: chat, agent: agent, model: model, effort: effort, account: account)
        }
    }

    func addAgent(_ agent: ChatAgent, name: String) async throws {
        switch self {
        case .mac(let c): try await c.addAgent(agent: agent, name: name)
        case .device(let r): try await r.addAgent(agent: agent, name: name)
        }
    }

    func renameAgent(_ account: String, name: String) async throws {
        switch self {
        case .mac(let c): try await c.renameAgent(account: account, name: name)
        case .device(let r): try await r.renameAgent(account: account, name: name)
        }
    }

    func removeAgent(_ account: String) async throws {
        switch self {
        case .mac(let c): try await c.removeAgent(account: account)
        case .device(let r): try await r.removeAgent(account: account)
        }
    }

    func checkSignIns() async throws {
        switch self {
        case .mac(let c): c.retrySignInCheck()
        case .device(let r): try await r.retrySignInCheck()
        }
    }

    func lookForVersions() async throws {
        switch self {
        case .mac(let c): _ = try await c.agentCopies(look: true)
        case .device(let r): _ = try await r.agentCopies(look: true)
        }
    }

    func updateAgent(_ agent: ChatAgent, to version: UpdateTo) async throws {
        switch self {
        case .mac(let c): try await c.updateAgent(agent: agent, to: version)
        case .device(let r): _ = try await r.updateAgent(agent: agent, to: version)
        }
    }

    func cancelLogin(_ login: String) async throws {
        switch self {
        case .mac(let c): try await c.cancelLogin(login: login)
        case .device(let r): try await r.cancelLogin(login: login)
        }
    }

    /// Answers the request `device` made at `askedMs`, and no other one.
    func answerAccess(device: String, allowed: Bool, askedMs: UInt64) async throws {
        switch self {
        case .mac(let c): try await c.answerDeviceAccess(device: device, allowed: allowed, askedMs: askedMs)
        case .device(let r): try await r.answerAccess(device: device, allowed: allowed, askedMs: askedMs)
        }
    }

    func setAccess(device: String, allowed: Bool) async throws {
        switch self {
        case .mac(let c): try await c.setDeviceAccess(device: device, allowed: allowed)
        case .device(let r): try await r.setAccess(device: device, allowed: allowed)
        }
    }

    /// This Mac's own core, where a chat's files are on this disk.
    var isMac: Bool {
        if case .mac = self { true } else { false }
    }

    func setMode(chat: String, mode: ChatMode) async throws {
        switch self {
        case .mac(let c): try await c.setChatMode(chatId: chat, mode: mode)
        case .device(let r): try await r.setChatMode(chatId: chat, mode: mode)
        }
    }

    func setFullAccess(chat: String, open: Bool) async throws {
        switch self {
        case .mac(let c): try await c.setFullAccess(chatId: chat, open: open)
        case .device(let r): try await r.setFullAccess(chatId: chat, open: open)
        }
    }

    func setLeavesSandbox(chat: String, leaves: Bool) async throws {
        switch self {
        case .mac(let c): try await c.setLeavesSandbox(chatId: chat, leaves: leaves)
        case .device(let r): try await r.setLeavesSandbox(chatId: chat, leaves: leaves)
        }
    }

    func liftRestriction(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.liftRestriction(chatId: chat)
        case .device(let r): try await r.liftRestriction(chatId: chat)
        }
    }

    func endFullAccess(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.endFullAccess(chatId: chat)
        case .device(let r): try await r.endFullAccess(chatId: chat)
        }
    }

    func addFullAccessHour(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.addFullAccessHour(chatId: chat)
        case .device(let r): try await r.addFullAccessHour(chatId: chat)
        }
    }

    func rename(chat: String, title: String) async throws {
        switch self {
        case .mac(let c): try await c.renameChat(chatId: chat, title: title)
        case .device(let r): try await r.renameChat(chatId: chat, title: title)
        }
    }

    func setGlyph(chat: String, glyph: String) async throws {
        switch self {
        case .mac(let c): try await c.setChatGlyph(chatId: chat, glyph: glyph)
        case .device(let r): try await r.setChatGlyph(chatId: chat, glyph: glyph)
        }
    }

    func setArchived(chat: String, archived: Bool) async throws {
        switch self {
        case .mac(let c): try await c.setChatArchived(chatId: chat, archived: archived)
        case .device(let r): try await r.setChatArchived(chatId: chat, archived: archived)
        }
    }

    /// While a turn runs, the message waits for its end.
    func send(chat: String, text: String, attachments: [String] = []) async throws {
        switch self {
        case .mac(let c):
            try await c.sendMessageWith(chatId: chat, text: text, attachments: attachments, timing: .afterTurn)
        case .device(let r):
            try await r.sendMessageWith(chatId: chat, text: text, attachments: attachments, timing: .afterTurn)
        }
    }

    func openAttachment(chat: String, seq: UInt64, id: String, mirror: Bool) async throws -> URL {
        let path: String
        switch self {
        case .mac(let c):
            path = try await c.openAttachment(chatId: chat, seq: seq, attachmentId: id, mirror: mirror)
        case .device(let r):
            path = try await r.openAttachment(chatId: chat, seq: seq, attachmentId: id)
        }
        return URL(filePath: path)
    }

    /// Brings a picture of a chat on another device to this Mac.
    func openPicture(chat: String, seq: UInt64, _ picture: RemotePicture, asked: Bool) async throws -> String {
        guard case .device(let r) = self else { throw CoreError.NotFound(message: "The picture isn't there.") }
        return try await r.openPicture(
            chatId: chat, seq: seq, reference: picture.reference, version: picture.version, asked: asked)
    }

    func allowProposalAgain(id: String, revision: UInt32) async throws {
        switch self {
        case .mac(let core): try await core.allowProposalAgain(id: id, revision: revision)
        case .device(let core): try await core.allowProposalAgain(id: id, revision: revision)
        }
    }

    func cancelMessage(chat: String, message: String) async throws {
        switch self {
        case .mac(let c): try await c.cancelMessage(chatId: chat, message: message)
        case .device(let r): try await r.cancelMessage(chatId: chat, message: message)
        }
    }

    func stop(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.stopChat(chatId: chat)
        case .device(let r): try await r.stopChat(chatId: chat)
        }
    }

    /// Queue, Continue, Retry and the usage-limit options, on the device
    /// that runs the chat.
    func turn(chat: String, action: TurnAction) async throws {
        switch self {
        case .mac(let c): try await c.turnAction(chatId: chat, action: action)
        case .device(let r): try await r.turnAction(chatId: chat, action: action)
        }
    }

    /// The over-budget card's answer (#282). Cancel on this Mac returns
    /// the message with its attachments; another device keeps them.
    func answerHandover(chat: String, choice: HandoverChoice) async throws -> ReturnedMessage? {
        switch self {
        case .mac(let c): return try await c.answerHandover(chatId: chat, choice: choice)
        case .device(let r):
            try await r.turnAction(chatId: chat, action: .handover(choice: choice))
            return nil
        }
    }

    func markSeen(chat: String) async throws {
        switch self {
        case .mac(let c): try await c.markChatSeen(chatId: chat)
        case .device(let r): try await r.markChatSeen(chatId: chat)
        }
    }

    func approveServers(card: String, look: [String], change: [String], always: Bool) async throws {
        switch self {
        case .mac(let c): try await c.approveServers(cardId: card, look: look, change: change, always: always)
        case .device(let r): try await r.approveServers(cardId: card, look: look, change: change, always: always)
        }
    }

    func endServer(chat: String, server: String) async throws {
        switch self {
        case .mac(let c): try await c.endServer(chatId: chat, server: server)
        case .device(let r): try await r.endServer(chatId: chat, server: server)
        }
    }

    func approvePair(card: String) async throws {
        switch self {
        case .mac(let c): try await c.approvePair(cardId: card)
        case .device(let r): try await r.approvePair(cardId: card)
        }
    }

    func approve(card: String, forProject: Bool) async throws {
        switch self {
        case .mac(let c): try await c.approve(cardId: card, forProject: forProject)
        case .device(let r): try await r.approve(cardId: card, forProject: forProject)
        }
    }

    func explain(_ what: ExplainTarget) async throws -> String? {
        switch self {
        case .mac(let c): try await c.explain(target: what)
        case .device(let r): try await r.explain(target: what)
        }
    }

    func deny(card: String) async throws {
        switch self {
        case .mac(let c): try await c.deny(cardId: card, reason: nil)
        case .device(let r): try await r.deny(cardId: card, reason: nil)
        }
    }

    func answerPlan(chat: String, request: String, approve: Bool) async throws {
        switch self {
        case .mac(let c):
            try await c.answerPlan(chatId: chat, request: request, approve: approve, feedback: nil)
        case .device(let r):
            try await r.answerPlan(chatId: chat, request: request, approve: approve, feedback: nil)
        }
    }

    func answerQuestions(chat: String, request: String, answers: [QuestionAnswer]) async throws {
        switch self {
        case .mac(let c): try await c.answerQuestions(chatId: chat, request: request, answers: answers)
        case .device(let r): try await r.answerQuestions(chatId: chat, request: request, answers: answers)
        }
    }

    func setFolder(project: String, folder: String?) async throws {
        switch self {
        case .mac(let c): try await c.setProjectFolder(projectId: project, folder: folder)
        case .device(let r): try await r.setProjectFolder(projectId: project, folder: folder)
        }
    }

    func setUp(project: String) async throws {
        switch self {
        case .mac(let c): try await c.setUpProject(projectId: project)
        case .device(let r): try await r.setUpProject(projectId: project)
        }
    }

    func previewMove(chat: String, to device: String) async throws -> MovePreview {
        switch self {
        case .mac(let c): try await c.previewMove(chatId: chat, device: device, folder: nil)
        case .device(let r): try await r.previewMove(chatId: chat, device: device, folder: nil)
        }
    }

    func moveChat(chat: String, to device: String, options: MoveOptions) async throws -> MoveStarted {
        switch self {
        case .mac(let c): try await c.moveChat(chatId: chat, device: device, options: options)
        case .device(let r): try await r.moveChat(chatId: chat, device: device, options: options)
        }
    }

    func deleteChat(chat: String, stop: Bool) async throws {
        switch self {
        case .mac(let c): try await c.deleteChat(chatId: chat, stop: stop)
        case .device(let r): try await r.deleteChat(chatId: chat, stop: stop)
        }
    }

    func subscribeTranscript(
        chat: String, window: WindowRequest, listener: TranscriptListener
    ) throws -> WindowScreenSubscription {
        switch self {
        case .mac(let c): try c.subscribeTranscript(chatId: chat, window: window, listener: listener)
        case .device(let r): r.subscribeTranscript(chatId: chat, window: window, listener: listener)
        }
    }
}

/// An approval card and the device it waits on.
public struct PlacedCard: Identifiable, Hashable {
    public let place: Place
    public let card: ApprovalCardView
    public let deviceName: String?

    public var id: String { "\(place.deviceId ?? "mac")/\(card.id)" }
}

/// Which sign-ins' browser callbacks this Mac relays, and which it couldn't
/// (the port is taken), with why. An entry lives only while its sign-in is
/// still under way on the device; once the device's page shows it ended or
/// gone, it is dropped, and the core has ended its listener.
public struct SignInRelays: Equatable, Sendable {
    /// Sign-ins whose callback this Mac listens for, or is about to.
    public private(set) var relaying: Set<String> = []
    /// Sign-ins whose callback this Mac couldn't listen for, and why: their
    /// card offers the code instead.
    public private(set) var problems: [String: String] = [:]

    /// Marked before the core binds the port, so a second click can't bind
    /// it again.
    mutating func started(_ login: String) { relaying.insert(login) }

    /// The listener is up: an earlier problem no longer applies.
    mutating func listening(_ login: String) { problems[login] = nil }

    mutating func failed(_ login: String, _ message: String) {
        relaying.remove(login)
        problems[login] = message
    }

    /// Keeps only entries for sign-ins the device still shows as under way.
    mutating func keep(only logins: [LoginRow]) {
        let live = Set(logins.filter { !$0.stage.ended }.map(\.id))
        relaying.formIntersection(live)
        problems = problems.filter { live.contains($0.key) }
    }
}
