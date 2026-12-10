import AitvarasCore
import AppKit
import Foundation
import Observation

/// The open core and every screen the window shows. Owns the
/// subscriptions; closing the session closes them.
@MainActor
@Observable
public final class AppSession {
    public let core: AitvarasCore
    public let projects = KeyedList<ProjectsPatch>()
    public let approvals = KeyedList<ApprovalsPatch>()
    public let chats = KeyedList<ChatsPatch>()
    public let activity: ActivityListController
    public private(set) var activityRetentionRevision: UInt64 = 0
    /// What the main area shows.
    public private(set) var selection: SidebarSelection = .newChat(project: nil)
    /// The selected chat's transcript, while a chat is selected.
    public private(set) var openChat: OpenChat?
    /// The last action that failed, in words for the user.
    public var lastError: String?
    /// The paired devices, in the Devices list's order.
    public private(set) var devices: [PairedDevice] = []
    /// This Mac's device id once it's connected to other devices.
    public private(set) var deviceId: String?
    /// Why this Mac can't reach other devices, when it can't.
    public private(set) var devicesProblem: String?

    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    @ObservationIgnored private var activitySubscription: WindowScreenSubscription?
    @ObservationIgnored private var devicesSubscription: ScreenSubscription?
    @ObservationIgnored private let firstContentGate = FirstContentGate<Screen>([.projects, .approvals, .chats, .activity])
    @ObservationIgnored private let notifier: MacNotifier

    private enum Screen { case projects, approvals, chats, activity }

    /// Whether this process may start agent CLIs: not when
    /// `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1` (isolated profiles).
    public nonisolated static var agentsAllowed: Bool {
        ProcessInfo.processInfo.environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] != "1"
    }

    /// Opens the core off the main thread and subscribes to every screen.
    /// `agentsEnabled` false (isolated profiles, tests) means chats never start a CLI.
    public static func open(
        database: URL, notifier: MacNotifier, agentsEnabled: Bool = AppSession.agentsAllowed
    ) async throws -> AppSession {
        let path = database.path
        let core = try await Task.detached(priority: .userInitiated) {
            try AitvarasCore.open(
                options: CoreOptions(dbPath: path, frameMs: nil, agentsEnabled: agentsEnabled),
                notifications: notifier)
        }.value
        return AppSession(core: core, notifier: notifier)
    }

    init(core: AitvarasCore, notifier: MacNotifier) {
        self.core = core
        self.notifier = notifier
        var requestWindow: (WindowRequest) -> Void = { _ in }
        activity = ActivityListController { requestWindow($0) }

        subscriptions.append(core.subscribeProjects(listener: PatchFeed<ProjectsPatch> { [weak self] in
            guard let self else { return }
            projects.apply($0)
            markLoaded(.projects)
        }))
        subscriptions.append(core.subscribeApprovals(listener: PatchFeed<ApprovalsPatch> { [weak self] in
            guard let self else { return }
            let before = Set(approvals.rows.map(\.id))
            approvals.apply($0)
            let now = Set(approvals.rows.map(\.id))
            // An answered card's notification is stale.
            notifier.withdraw(Array(before.subtracting(now)))
            refreshBadge()
            markLoaded(.approvals)
        }))
        subscriptions.append(core.subscribeChats(listener: PatchFeed<ChatsPatch> { [weak self] in
            guard let self else { return }
            chats.apply($0)
            markLoaded(.chats)
            markOpenChatSeen()
        }))
        let subscription = core.subscribeActivity(
            window: .tail(rows: ActivityListController.tailRows),
            listener: PatchFeed<ActivityPatch> { [weak self] in
                guard let self else { return }
                activity.apply($0)
                markLoaded(.activity)
            })
        activitySubscription = subscription
        requestWindow = { [weak subscription] in subscription?.setWindow(window: $0) }
    }

    /// Returns once every screen has its first content, so the window
    /// never opens empty, or after `limit`, so a slow or failing screen
    /// never hides the app. True if every screen loaded in time.
    @discardableResult
    public func firstContent(within limit: Duration) async -> Bool {
        await firstContentGate.wait(within: limit)
    }

    /// The Dock shows how many cards wait, on this Mac and paired devices.
    private func refreshBadge() {
        let count = allApprovals.count
        NSApp?.dockTile.badgeLabel = count == 0 ? nil : "\(count)"
    }

    private func markLoaded(_ screen: Screen) {
        firstContentGate.markLoaded(screen)
    }

    /// Stops every subscription; no listener runs after this returns.
    public func close() async {
        await openChat?.close()
        openChat = nil
        // Ends the agent CLIs; running turns show as stopped next time.
        await core.shutdown()
        for device in devices { await device.close() }
        devices = []
        await devicesSubscription?.close()
        devicesSubscription = nil
        for subscription in subscriptions { await subscription.close() }
        await activitySubscription?.close()
        subscriptions = []
        activitySubscription = nil
    }

    // MARK: Chats

    /// The chats of one project on this Mac and on paired devices, newest
    /// activity first.
    public func chats(in project: String) -> [PlacedChat] {
        var all = chats.rows.filter { $0.projectId == project }.map { PlacedChat(place: .mac, chat: $0) }
        for device in devices {
            all += device.chats.rows.filter { $0.projectId == project }
                .map { PlacedChat(place: .device(device.id), chat: $0) }
        }
        return all.sorted { $0.chat.updatedMs > $1.chat.updatedMs }
    }

    /// A chat's row, wherever it runs.
    public func summary(of chat: String, on place: Place) -> ChatSummary? {
        chatRows(on: place).first { $0.id == chat }
    }

    private func chatRows(on place: Place) -> [ChatSummary] {
        switch place {
        case .mac: chats.rows
        case .device(let id): device(id)?.chats.rows ?? []
        }
    }

    public func device(_ id: String) -> PairedDevice? {
        devices.first { $0.id == id }
    }

    /// "This Mac" or the device's name.
    public func name(of place: Place) -> String {
        switch place {
        case .mac: "This Mac"
        case .device(let id): device(id)?.name ?? "Another device"
        }
    }

    /// The General project's ID, once the projects have loaded.
    public var generalProjectId: String? {
        projects.rows.first(where: \.isGeneral)?.id
    }

    /// Where a new chat in `project` can run: on each device that has a
    /// folder for it, and on this Mac when it has one, when it's General, or
    /// when no device has one. This Mac comes first and is the default.
    public func places(for project: String?) -> [Place] {
        guard let project = project ?? generalProjectId else { return [.mac] }
        // One device keeps the files: its chats run only there.
        if case .oneDevice(let device) = projects.rows.first(where: { $0.id == project })?.storage {
            return [place(ofDevice: device)]
        }
        let general = projects.rows.first { $0.id == project }?.isGeneral ?? false
        let macFolder = projects.rows.first { $0.id == project }?.folder != nil
        let others = devices.filter { $0.isOnline && $0.folder(for: project) != nil }
            .map { Place.device($0.id) }
        return Self.places(macHasFolder: macFolder, isGeneral: general, others: others)
    }

    static func places(macHasFolder: Bool, isGeneral: Bool, others: [Place]) -> [Place] {
        if macHasFolder || isGeneral || others.isEmpty { return [.mac] + others }
        return others
    }

    /// Shows a chat, a new-chat composer, the activity log or the devices.
    public func select(_ selection: SidebarSelection) {
        guard selection != self.selection else { return }
        self.selection = selection
        let previous = openChat
        openChat = nil
        if let previous { Task { await previous.close() } }
        guard case .chat(let id, let place) = selection else { return }
        do {
            guard let target = target(place) else { throw CoreError.NotFound(message: "That device isn't paired anymore.") }
            openChat = try OpenChat(id: id, place: place, target: target, actions: transcriptActions(target))
        } catch {
            lastError = Self.describe(error)
        }
        markOpenChatSeen()
    }

    func target(_ place: Place) -> ChatTarget? {
        switch place {
        case .mac: .mac(core)
        case .device(let id): device(id).map { .device($0.remote) }
        }
    }

    /// The open chat counts as seen while it's on screen.
    private func markOpenChatSeen() {
        guard let chat = openChat,
              summary(of: chat.id, on: chat.place)?.unseen == true
        else { return }
        let id = chat.id
        run(chat.target) { try await $0.markSeen(chat: id) }
    }

    /// Starts a chat with its first message on `place` and shows it.
    public func startChat(
        in project: String?, on place: Place = .mac, agent: ChatAgent, text: String, mode: ChatMode? = nil
    ) async -> Bool {
        guard let project = project ?? generalProjectId, let target = target(place) else { return false }
        do {
            let id = try await target.startChat(project: project, agent: agent, text: text, mode: mode)
            select(.chat(id, on: place))
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    func projectMode(in project: String?, on place: Place) -> ChatMode? {
        guard let id = project ?? generalProjectId else { return nil }
        switch place {
        case .mac: return projects.rows.first { $0.id == id }?.mode
        case .device(let deviceID): return device(deviceID)?.projects.rows.first { $0.id == id }?.mode
        }
    }

    func setMode(_ mode: ChatMode, for chat: OpenChat) async {
        do {
            try await chat.target.setMode(chat: chat.id, mode: mode)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Sends a message to the open chat. False when it was refused (the
    /// composer keeps the text).
    public func send(_ text: String) async -> Bool {
        guard let chat = openChat else { return false }
        do {
            try await chat.target.send(chat: chat.id, text: text)
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    func compact(_ chat: OpenChat) async {
        do {
            try await chat.target.send(chat: chat.id, text: "/compact")
        } catch {
            lastError = Self.describe(error)
        }
    }

    public func stopOpenChat() {
        guard let chat = openChat else { return }
        let id = chat.id
        run(chat.target) { try await $0.stop(chat: id) }
    }

    /// Sets the folder a project's agents work in on this Mac.
    public func setFolder(_ folder: URL?, for project: String) {
        perform { try await $0.setProjectFolder(projectId: project, folder: folder?.path) }
    }

    // MARK: Moving chats (#162)

    /// The device ID of `place`, as other devices know it.
    func deviceId(of place: Place) -> String? {
        switch place {
        case .mac: deviceId
        case .device(let id): id
        }
    }

    /// The place of a device ID: this Mac or a paired device.
    func place(ofDevice id: String) -> Place {
        id == deviceId ? .mac : .device(id)
    }

    /// Where a chat on `place` can move to: this Mac and the online paired
    /// devices, without the one it runs on.
    func moveTargets(from place: Place) -> [Place] {
        let all: [Place] = [.mac] + devices.filter(\.isOnline).map { .device($0.id) }
        return all.filter { $0 != place }
    }

    /// What moving `chat` to `place` would do; `nil` after an error.
    func previewMove(_ chat: OpenChat, to place: Place) async -> MovePreview? {
        guard let to = deviceId(of: place) else {
            lastError = "This Mac isn't connected to other devices yet."
            return nil
        }
        do {
            return try await chat.target.previewMove(chat: chat.id, to: to)
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    /// Moves `chat` to `place`. Once it arrived there, it opens there.
    /// With `prepare`, the agent first gets a turn to prepare the handover.
    func moveChat(
        _ chat: OpenChat, to place: Place, moveAnyway: Bool, prepare: Bool
    ) async -> MoveStarted? {
        guard let to = deviceId(of: place) else { return nil }
        do {
            let started = try await chat.target.moveChat(
                chat: chat.id, to: to,
                options: MoveOptions(folder: nil, moveAnyway: moveAnyway, prepare: prepare))
            if started == .moved { follow(chat.id, to: place) }
            return started
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    /// Opens the moved chat on its new device as soon as its row is there.
    private func follow(_ chat: String, to place: Place) {
        Task {
            for _ in 0..<100 {
                if summary(of: chat, on: place) != nil {
                    if case .chat(chat, _) = selection { select(.chat(chat, on: place)) }
                    return
                }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    /// Sets how the project's files reach other devices (replicated).
    func setStorage(_ storage: ProjectStorage, for project: String) {
        perform { try await $0.setProjectStorage(projectId: project, storage: storage) }
    }

    /// Sets which device the project's new chats run on (replicated).
    func setRunsOn(_ runsOn: NewChatsRunOn, for project: String) {
        perform { try await $0.setProjectRunsOn(projectId: project, runsOn: runsOn) }
    }

    /// The place a new chat in `project` starts on: the project's "New chats
    /// run on" device when it is offered, else the first offered place.
    func defaultPlace(for project: String?) -> Place {
        let offered = places(for: project)
        let id = project ?? generalProjectId
        if case .device(let device) = projects.rows.first(where: { $0.id == id })?.runsOn {
            let place = place(ofDevice: device)
            if offered.contains(place) { return place }
        }
        return offered.first ?? .mac
    }

    private func transcriptActions(_ target: ChatTarget) -> TranscriptActions {
        TranscriptActions(
            approve: { [weak self] card, forProject in
                self?.run(target) { try await $0.approve(card: card, forProject: forProject) }
            },
            deny: { [weak self] card in
                self?.run(target) { try await $0.deny(card: card) }
            },
            answerPlan: { [weak self] request, approve in
                guard let self, let id = openChat?.id else { return }
                run(target) { try await $0.answerPlan(chat: id, request: request, approve: approve) }
            },
            answerQuestions: { [weak self] request, answers in
                guard let self, let id = openChat?.id else { return }
                run(target) { try await $0.answerQuestions(chat: id, request: request, answers: answers) }
            })
    }

    // MARK: Other devices (#146)

    /// Connects to paired devices with this Mac's key from `keys`, outgoing
    /// only. A failure (a locked Keychain) shows on the Devices page; local
    /// work never waits for it.
    public func connectDevices(
        keys: DeviceKeyStore, peersFile: URL, name: String, version: String
    ) async {
        guard deviceId == nil else { return }
        do {
            deviceId = try await core.connectDevices(
                keys: keys, peersPath: peersFile.path, deviceName: name, appVersion: version)
            devicesProblem = nil
            devicesSubscription = core.subscribeDevices(listener: PatchFeed<DevicesPatch> { [weak self] in
                guard let self else { return }
                for case .reset(let rows) in $0 { showDevices(rows) }
            })
        } catch {
            devicesProblem = Self.describe(error)
        }
    }

    private func showDevices(_ rows: [DeviceRow]) {
        var next: [PairedDevice] = []
        for row in rows {
            if let known = device(row.id) {
                known.update(row)
                next.append(known)
            } else if let remote = try? core.device(device: row.id) {
                let device = PairedDevice(row: row, remote: remote)
                device.onChange = { [weak self] in
                    self?.refreshBadge()
                    self?.markOpenChatSeen()
                }
                next.append(device)
            }
        }
        let gone = devices.filter { old in !next.contains { $0 === old } }
        devices = next
        refreshBadge()
        for device in gone {
            if openChat?.place == .device(device.id) { select(.devices) }
            Task { await device.close() }
        }
    }

    /// Pairs with the device that showed `link` (`aitvarasd pair` prints
    /// one). True when it worked.
    public func pair(link: String) async -> Bool {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !link.isEmpty else { return false }
        guard deviceId != nil else {
            lastError = devicesProblem ?? "This Mac isn't connected to other devices yet."
            return false
        }
        // A removed Mac comes back with a new key, and so a new id.
        defer { deviceId = core.deviceId() }
        do {
            _ = try await core.pair(link: link)
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// Stops trusting a paired device on this Mac.
    public func unpair(_ device: PairedDevice) {
        Task {
            do {
                try await core.unpair(device: device.id)
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    /// Lists a folder on `place` for the folder picker; `nil` is its home.
    public func listFolder(_ path: String?, on place: Place, hidden: Bool) async -> FolderListing? {
        do {
            switch place {
            case .mac: return try await core.listFolder(path: path, hidden: hidden)
            case .device(let id):
                guard let device = device(id) else { return nil }
                return try await device.remote.listFolder(path: path, hidden: hidden)
            }
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    /// Sets (or with `nil` removes) the project's folder on `place`.
    public func setFolder(_ path: String?, for project: String, on place: Place) {
        guard let target = target(place) else { return }
        run(target) { try await $0.setFolder(project: project, folder: path) }
    }

    /// Creates `~/Aitvaras/Projects/<name>` on the device and uses it.
    public func createDefaultFolder(for project: String, on device: PairedDevice) {
        let remote = device.remote
        Task {
            do { try await remote.createProjectFolder(projectId: project) } catch {
                lastError = Self.describe(error)
            }
        }
    }

    /// Asks `device` to sign `cli` in. Its approval card shows on the
    /// Devices page; nothing runs there until it's approved.
    public func signIn(_ cli: SignInCli, on device: PairedDevice) {
        let remote = device.remote
        Task {
            do {
                device.remember(login: try await remote.startLogin(cli: cli))
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    /// Opens the sign-in link in the default browser. For a CLI that calls
    /// back to `localhost`, this Mac listens on that port first and relays
    /// the callback; when it can't (the port is taken), the card offers the
    /// code instead. Only `https` links open.
    public func openSignIn(_ login: LoginRow, on device: PairedDevice) async {
        guard let link = login.link, let url = URL(string: link), url.scheme == "https" else { return }
        if login.relaysCallback, let port = login.callbackPort, !device.relays.relaying.contains(login.id) {
            device.markRelaying(login.id)
            do {
                try await device.remote.relayLogin(login: login.id, port: port)
                device.markRelayed(login.id)
            } catch {
                // Shown on the card, which switches to the code: opening the
                // page now would lead nowhere.
                device.markRelayProblem(login.id, Self.describe(error))
                return
            }
        }
        NSWorkspace.shared.open(url)
    }

    /// Opens the page that shows a code to paste (the fallback).
    public func openCodePage(_ login: LoginRow) {
        guard let link = login.fallbackLink, let url = URL(string: link), url.scheme == "https" else { return }
        NSWorkspace.shared.open(url)
    }

    /// Hands a pasted code to the CLI on the device. Nothing keeps it.
    public func pasteCode(_ code: String, for login: LoginRow, on device: PairedDevice) async -> Bool {
        let code = code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty else { return false }
        do {
            try await device.remote.pasteLoginCode(login: login.id, code: code)
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    public func cancelSignIn(_ login: LoginRow, on device: PairedDevice) {
        let remote = device.remote
        Task {
            do { try await remote.cancelLogin(login: login.id) } catch {
                lastError = Self.describe(error)
            }
        }
    }

    // MARK: Actions

    /// Waiting cards on this Mac and on every paired device.
    public var allApprovals: [PlacedCard] {
        approvals.rows.map { PlacedCard(place: .mac, card: $0, deviceName: nil) }
            + devices.flatMap { device in
                device.approvals.rows.map {
                    PlacedCard(place: .device(device.id), card: $0, deviceName: device.name)
                }
            }
    }

    public func approve(_ card: PlacedCard, forProject: Bool) {
        guard let target = target(card.place) else { return }
        let id = card.card.id
        run(target) { try await $0.approve(card: id, forProject: forProject) }
    }

    public func deny(_ card: PlacedCard) {
        guard let target = target(card.place) else { return }
        let id = card.card.id
        run(target) { try await $0.deny(card: id) }
    }

    public func createProject(named name: String) {
        perform { _ = try await $0.createProject(name: name) }
    }

    public func runDemo(_ action: DemoAction, project: ProjectRow? = nil) {
        do {
            _ = try core.runDemo(action: action, projectId: project?.id)
        } catch {
            lastError = Self.describe(error)
        }
    }

    public func seedDemo(entries: UInt32) {
        perform { try await $0.seedDemo(entries: entries) }
    }

    func clearActivity(days: UInt32, listener: ActivityClearListener) async throws -> UInt64? {
        let removed = try await core.clearActivity(days: days, listener: listener)
        if removed != nil {
            activityRetentionRevision &+= 1
        }
        return removed
    }

    public func search(_ query: String, limit: UInt32 = 50) async -> ActivitySearch? {
        do {
            return try await core.searchActivity(query: query, limit: limit)
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    private func perform(_ action: @escaping @Sendable (AitvarasCore) async throws -> Void) {
        let core = core
        Task {
            do {
                try await action(core)
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    private func run(_ target: ChatTarget, _ action: @escaping @Sendable (ChatTarget) async throws -> Void) {
        Task {
            do {
                try await action(target)
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    static func describe(_ error: Error) -> String {
        switch error {
        case CoreError.NotFound(let message), CoreError.AlreadyDecided(let message),
             CoreError.Invalid(let message), CoreError.Storage(let message),
             CoreError.Unreachable(let message), CoreError.GitStateChanged(let message):
            message
        default:
            error.localizedDescription
        }
    }
}

/// What the main area shows.
public enum SidebarSelection: Hashable, Sendable {
    /// A chat and the device that runs it.
    case chat(String, on: Place = .mac)
    /// An empty transcript and a ready composer in a project (General when
    /// `nil`); the first Send creates the chat.
    case newChat(project: String?)
    case activity
    /// Paired devices, pairing, and each device's page and sign-ins.
    case devices
}

/// A chat row and the device that runs it.
public struct PlacedChat: Identifiable, Hashable {
    public let place: Place
    public let chat: ChatSummary

    public var id: String { "\(place.deviceId ?? "mac")/\(chat.id)" }
}
