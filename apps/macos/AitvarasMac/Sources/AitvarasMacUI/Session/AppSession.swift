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
    let find: ChatFinder
    let search: ChatFinder
    public let projects = KeyedList<ProjectsPatch>()
    public let approvals = KeyedList<ApprovalsPatch>()
    public let chats = KeyedList<ChatsPatch>()
    /// Other devices' chats kept here as read-only copies (D11).
    public let mirrors = KeyedList<MirrorsPatch>()
    public let activity: ActivityListController
    /// Settings (#232): every setting, Always allow grants, MCP servers.
    public let settings: SettingsModel
    /// The Memory page (#224).
    public let memory: MemoryModel
    /// This Mac's updates (#148).
    public let updates: UpdatesModel
    /// This Mac's agents, their accounts and sign-ins (#344); `nil` until
    /// the core sent them.
    var agents: AgentsView?
    /// This Mac's agents' usage limits.
    private var usage: [AgentUsage] = []
    public private(set) var activityRetentionRevision: UInt64 = 0
    /// Clearing the log of each place, for `clearing(on:)`.
    @ObservationIgnored var clearings: [Place: ActivityClearing] = [:]
    /// What the main area shows.
    public private(set) var selection: SidebarSelection = .newChat(project: nil)
    /// What was open when Settings came up.
    private var beforeSettings: SidebarSelection = .newChat(project: nil)
    /// The chat, copy or new chat that was open last.
    private var lastChat: SidebarSelection = .newChat(project: nil)
    /// What went wrong with an account's sign-in on this side: its device
    /// didn't answer, or a code was refused.
    private(set) var signInProblems: [SignInSpot: SignInProblem] = [:]
    /// Sign-ins asked for whose row hasn't come yet.
    private(set) var signInsStarting: Set<SignInSpot> = []
    /// The selected chat's transcript, while a chat is selected.
    public private(set) var openChat: OpenChat? {
        didSet { tellNotifier() }
    }
    /// The commands the user runs from chats on this Mac (D39). Each paired
    /// device has its own (`commands(on:)`).
    let commands: Commands
    /// The pictures that came from other devices.
    private let pictures = PictureShelf()
    /// The open chat's subchats; `nil` in a copy and in a subchat.
    private(set) var subchats: Subchats?
    /// Cards of other chats over the open one.
    let waiting = WaitingModel()
    @ObservationIgnored private let presence: UserPresence
    let foldedChats = FoldedChats(FoldedChats.list)
    let foldedStrips = FoldedChats(FoldedChats.strip)
    /// How each chat's running turn shows its panel (activity-panel.md).
    @ObservationIgnored private var panelMemories: [SidebarSelection: PanelMemory] = [:]
    /// The unsent message of every chat (chat.md, "Drafts").
    let drafts: Drafts
    /// The folder being picked on a paired device.
    var pickingFolder: FolderRequest?
    /// The project whose files on another device are looked at.
    var viewingFiles: FilesRequest?
    /// The project being created, kept while the user looks elsewhere.
    var projectDraft: ProjectDraft?
    /// The device Add Agent… is open for.
    var addingAgent: AddAgentRequest?
    var projectDeletion: ProjectDeletionCard?
    /// The chat whose dialog asks whether to delete it.
    var chatDeletion: PlacedChat?
    var requestingProjectDeletion = false
    var answeringProjectDeletion = false
    var closingProjectDeletion = false
    /// The last action that failed, in words for the user.
    public var lastError: String?
    /// A move the sidebar asked for; the open chat's composer opens the
    /// Move sheet for it.
    var pendingMove: Place?
    /// The models each agent's CLI offers on this Mac, for the Model chip
    /// (#282). Empty until read, or when a CLI lists none.
    public private(set) var agentModels: [ChatAgent: [ChatModel]] = [:]
    /// Per agent, why this Mac can't offer a model another device has (#637).
    public private(set) var modelNotes: [ChatAgent: [String]] = [:]
    /// The first warning on local models, until the user has read it on this
    /// Mac. The core remembers that.
    private(set) var showsLocalModelWarning = false
    /// This Mac's model servers as last seen; they are asked only while
    /// something shows them.
    var macModelServers: [ModelServerRow]?
    /// This Mac's search service, from when its page is first shown.
    var macWebSearch: WebSearchView?
    @ObservationIgnored var webSearchSubscription: ScreenSubscription?
    /// Speaking a message instead of typing it.
    let dictation: Dictation
    /// Read once per run; the core reads a CLI's list again at its start
    /// when the CLI changed.
    @ObservationIgnored private var modelsLoaded = false
    var attachmentPreview: URL?
    /// A file from another device in Quick Look, over any page.
    var filePreview: URL?
    /// This Mac's files from and for the other devices.
    public let files = DeviceFiles()
    /// The paired devices, in the Devices list's order.
    public private(set) var devices: [PairedDevice] = []
    /// This Mac's device id once it's connected to other devices.
    public private(set) var deviceId: String?
    /// Why this Mac can't reach other devices, when it can't.
    public private(set) var devicesProblem: String?
    /// The question about the device key in front of the window: macOS is
    /// about to ask for the login password, or reading the key failed.
    public internal(set) var deviceKeyNotice: DeviceKeyNotice?
    /// What `connectDevices` was last called with, to try again.
    @ObservationIgnored private var pendingDevices: PendingDevices?
    /// The user saw why macOS asks and chose Continue.
    @ObservationIgnored private var keyQuestionExplained = false
    @ObservationIgnored private var connectingDevices = false
    /// Whether this Mac belongs to the user's devices, and which wait for
    /// an OK.
    public private(set) var group = GroupView(state: .alone, waiting: [], pairingOpen: false)
    /// The pairing link this Mac shows, while it works.
    public private(set) var pairingOffer: PairingOffer?

    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    /// The log of another device, while the Activity page shows it.
    var deviceLog: DeviceLog?
    @ObservationIgnored private var activitySubscription: WindowScreenSubscription?
    @ObservationIgnored private var devicesSubscription: ScreenSubscription?
    @ObservationIgnored private var groupSubscription: ScreenSubscription?
    @ObservationIgnored private let userCheck: UserCheck
    @ObservationIgnored private let firstContentGate = FirstContentGate<Screen>([.projects, .approvals, .chats, .activity, .drafts])
    @ObservationIgnored let notifier: MacNotifier
    /// About the chats of paired devices.
    @ObservationIgnored private lazy var notices = ChatNotices(
        now: .init(
            notifies: { [unowned self] in settings.isOn("device.notifications") },
            sound: { [unowned self] in settings.isOn("device.notifications.sound") },
            inFront: { NSApp?.isActive == true },
            looksAt: { [unowned self] device, chat in
                NSApp?.isActive == true && openChat?.id == chat && openChat?.place == .device(device)
            }),
        time: { [core] in await core.timeToNotify(owner: $0) },
        post: { [notifier] in notifier.postForDevice($0, opening: $1) },
        withdraw: { [notifier] in notifier.withdraw($0) })
    /// What a pressed notification is about, until it is here.
    @ObservationIgnored var opening: SidebarSelection?
    @ObservationIgnored private let keepAwake = KeepAwake()
    @ObservationIgnored private let noNap = NoNap()
    @ObservationIgnored private let lookout: Lookout

    private enum Screen { case projects, approvals, chats, activity, drafts }

    /// Whether this process may start agent CLIs: not when
    /// `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1` (isolated profiles).
    public nonisolated static var agentsAllowed: Bool {
        ProcessInfo.processInfo.environment["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] != "1"
    }

    /// Opens the core off the main thread and subscribes to every screen.
    /// `agentsEnabled` false (isolated profiles, tests) means chats never start a CLI.
    public static func open(
        database: URL, notifier: MacNotifier, agentsEnabled: Bool = AppSession.agentsAllowed,
        userCheck: UserCheck = SystemUserCheck()
    ) async throws -> AppSession {
        let path = database.path
        let core = try await Task.detached(priority: .userInitiated) {
            Dictation.keepOutOfBackups(database.deletingLastPathComponent())
            return try AitvarasCore.open(
                options: CoreOptions(dbPath: path, frameMs: nil, agentsEnabled: agentsEnabled),
                notifications: notifier)
        }.value
        return AppSession(core: core, notifier: notifier, userCheck: userCheck)
    }

    /// What new chats start with, by project (`loadNewChatDefault`).
    private var newChatDefaults: [String: ModelChoice] = [:]
    /// The account last used in a project that only another device has.
    private var usedElsewhere: [String: ModelChoice] = [:]

    /// Model context sizes learned from turns, for the model picker.
    let contextSizes = ContextSizes()

    init(
        core: AitvarasCore, notifier: MacNotifier, userCheck: UserCheck = SystemUserCheck(),
        microphone: any Microphone = SystemMicrophone()
    ) {
        self.core = core
        find = ChatFinder(core: core)
        search = ChatFinder(core: core)
        var report: @MainActor (Error) -> Void = { _ in }
        commands = Commands(core: core) { report($0) }
        self.notifier = notifier
        self.userCheck = userCheck
        presence = UserPresence(core: core)
        lookout = Lookout { [core] in try? await core.lookForDevices() }
        var requestWindow: (WindowRequest) -> Void = { _ in }
        activity = ActivityListController { requestWindow($0) }
        settings = SettingsModel(core: core)
        memory = MemoryModel(core: core)
        drafts = Drafts { [core] place, text, attachments, pick in
            try await core.saveDraft(place: place, text: text, attachments: attachments, pick: pick)
        }
        dictation = Dictation(core: core, microphone: microphone, drafts: drafts)
        updates = UpdatesModel(core: core, enabled: Self.agentsAllowed)
        settings.applyUpdates = { [updates] check, keep, automatic in
            updates.apply(checkAutomatically: check, keepVersion: keep, automatic: automatic)
        }

        activity.explain = { [weak self] in self?.explanation(of: $0) }
        settings.explainModels = { [weak self] in self?.explainModels($0) ?? [] }
        report = { [weak self] error in self?.lastError = AppSession.describe(error) }
        settings.report = { [weak self] error in self?.lastError = AppSession.describe(error) }
        memory.report = { [weak self] error in self?.lastError = AppSession.describe(error) }
        dictation.speaks = { [presence] in presence.speaks(at: ProcessInfo.processInfo.systemUptime) }
        dictation.report = { [weak self] error in self?.lastError = AppSession.describe(error) }
        drafts.report = { [weak self] error in self?.lastError = AppSession.describe(error) }
        drafts.kept = { [weak self] draft in
            guard let self else { return draft.pick }
            // A subchat's parent may change at any time.
            if case .newSubchat = draft.place { draft.pick = keptPick(draft) }
            return keptPick(draft)
        }
        drafts.load { try await core.drafts() } then: { [weak self] in
            self?.markLoaded(.drafts)
            // After the drafts, so a text goes in where the cursor was.
            self?.followDictation()
        }
        FilePreview.open = { [weak self] path in self?.preview(file: path) }
        FilePreview.watchSpace()
        for change in [NSApplication.didBecomeActiveNotification, NSApplication.didResignActiveNotification] {
            NotificationCenter.default.addObserver(forName: change, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.tellNotifier() }
            }
        }
        subscriptions.append(core.subscribeProjects(listener: PatchFeed<ProjectsPatch> { [weak self] in
            guard let self else { return }
            projects.apply($0)
            markLoaded(.projects)
        }))
        subscriptions.append(core.subscribeFiles(listener: PatchFeed<FilesPatch> { [weak self] in
            self?.files.apply($0)
        }))
        subscriptions.append(core.subscribeApprovals(listener: PatchFeed<ApprovalsPatch> { [weak self] in
            guard let self else { return }
            let before = Set(approvals.rows.map(\.id))
            approvals.apply($0)
            let now = Set(approvals.rows.map(\.id))
            // An answered card's notification is stale.
            notifier.withdraw(Array(before.subtracting(now)))
            markLoaded(.approvals)
        }))
        subscriptions.append(core.subscribeChats(listener: PatchFeed<ChatsPatch> { [weak self] in
            guard let self else { return }
            chats.apply($0)
            find.refresh()
            search.refresh()
            markLoaded(.chats)
            markOpenChatSeen()
            // Only this Mac's own chats keep it awake.
            keepAwake.set(chats.rows.contains { $0.keepAwake })
            followSelection()
            followNotice()
        }))
        subscriptions.append(core.subscribeMirrors(listener: PatchFeed<MirrorsPatch> { [weak self] in
            guard let self else { return }
            mirrors.apply($0)
            find.refresh()
            search.refresh()
            followSelection()
        }))
        subscriptions.append(core.subscribeCommands(listener: PatchFeed<CommandRow> { [weak self] in
            self?.commands.show($0)
        }))
        subscriptions.append(core.subscribeWork(listener: noNap))
        lookout.start()
        subscriptions.append(core.subscribeAgents(listener: AgentsFeed { [weak self] in self?.agents = $0 }))
        subscriptions.append(core.subscribeUsage(listener: PatchFeed<UsagePatch> { [weak self] patches in
            for case .reset(let agents) in patches { self?.usage = agents }
        }))
        let subscription = core.subscribeActivity(
            window: .tail(rows: ActivityListController.tailRows),
            listener: PatchFeed<ActivityPatch> { [weak self] in
                guard let self else { return }
                activity.apply($0)
                markLoaded(.activity)
            })
        followSubchats()
        followWaiting()
        activitySubscription = subscription
        requestWindow = { [weak subscription] in subscription?.setWindow(window: $0) }
    }

    private func followDictation() {
        subscriptions.append(core.subscribeDictation(listener: DictationFeed { [weak self] in
            self?.dictation.apply($0)
        }))
    }

    /// Returns once every screen has its first content, so the window
    /// never opens empty, or after `limit`, so a slow or failing screen
    /// never hides the app. True if every screen loaded in time.
    @discardableResult
    public func firstContent(within limit: Duration) async -> Bool {
        await firstContentGate.wait(within: limit)
    }

    /// Takes along the notifications of requests that were answered, here or
    /// on another device, or ended. One of an offline device may still wait.
    private func followAsks() {
        let waits = Set(accessAsks.compactMap { $0.notification(me: deviceId) })
        let offline = devices.filter { !$0.isOnline }.map { "device-asks-\($0.id)-" }
        // The first page of a device after the start: an earlier run of the
        // app may have left a notification.
        let known = devices.filter { $0.isOnline && $0.details != nil }.map(\.id) + [groupRead ? deviceId : nil].compactMap { $0 }
        for id in known where askedOnce.insert(id).inserted {
            notifier.withdrawOthers(prefix: "device-asks-\(id)-", keeping: waits)
        }
        let ended = shownAsks.filter { id in !waits.contains(id) && !offline.contains { id.hasPrefix($0) } }
        notifier.withdraw(Array(ended))
        shownAsks = shownAsks.subtracting(ended).union(waits)
    }

    private func markLoaded(_ screen: Screen) {
        firstContentGate.markLoaded(screen)
    }

    @ObservationIgnored private(set) var isClosed = false

    /// Stops every subscription; no listener runs after this returns.
    public func close() async {
        isClosed = true
        await closeProjectDeletion()
        await dictation.close()
        await drafts.close()
        find.close()
        search.close()
        await settings.flush()
        await memory.close()
        keepAwake.set(false)
        await openChat?.close()
        openChat = nil
        await subchats?.close()
        subchats = nil
        await waiting.chats.close()
        presence.stop()
        lookout.stop()
        // Ends the agent CLIs; running turns show as stopped next time.
        await core.shutdown()
        await deviceLog?.close()
        deviceLog = nil
        for device in devices { await device.close() }
        devices = []
        await devicesSubscription?.close()
        devicesSubscription = nil
        await groupSubscription?.close()
        groupSubscription = nil
        pairingOffer = nil
        for subscription in subscriptions { await subscription.close() }
        noNap.close()
        await activitySubscription?.close()
        subscriptions = []
        activitySubscription = nil
    }

    // MARK: Chats

    /// The chats of one project on this Mac and on paired devices, newest
    /// activity first, with other devices' mirrored chats where their
    /// device can't show them live.
    public func chats(in project: String) -> [PlacedChat] {
        var live = chats.rows.filter { $0.projectId == project }.map { PlacedChat(place: .mac, chat: $0) }
        for device in devices {
            live += device.chats.rows.filter { $0.projectId == project }
                .map { PlacedChat(place: .device(device.id), chat: $0) }
        }
        let copies = mirrors.rows.filter { $0.chat.projectId == project }
        // A device that took its permission back counts as an offline one.
        let online = Set(devices.filter(\.isCurrent).map(\.id))
        return Self.merge(live: live, mirrors: copies, online: online)
    }

    /// One row per chat: a live row from this Mac or an online device wins;
    /// a mirror stands in for its chat otherwise, also for an offline
    /// device's last-known row.
    static func merge(live: [PlacedChat], mirrors: [MirroredChat], online: Set<String>) -> [PlacedChat] {
        func isLive(_ placed: PlacedChat) -> Bool {
            switch placed.place {
            case .mac: true
            case .device(let id): online.contains(id)
            }
        }
        let shownLive = Set(live.filter(isLive).map(\.chat.id))
        let mirrored = Set(mirrors.map(\.chat.id))
        var all = live.filter { isLive($0) || !mirrored.contains($0.chat.id) }
        all += mirrors.filter { !shownLive.contains($0.chat.id) }
            .map { PlacedChat(place: .device($0.owner), chat: $0.chat, mirror: $0) }
        return all.sorted { $0.chat.updatedMs > $1.chat.updatedMs }
    }

    /// Where a linked chat (continued from or as) opens, if this Mac can
    /// show it: live on its device, else from the copy kept here. A link
    /// without a device names the device that sent the row (`from`).
    func open(_ link: ChatLink, from place: Place) -> (SidebarSelection, ChatSummary)? {
        let device = link.device ?? deviceId(of: place)
        let at = device.map { self.place(ofDevice: $0) } ?? place
        if let live = summary(of: link.chat, on: at), at == .mac || isCurrent(owner: device ?? "") {
            return (.chat(link.chat, on: at), live)
        }
        // It may have moved to this Mac since the link was made.
        if let here = summary(of: link.chat, on: .mac) { return (.chat(link.chat, on: .mac), here) }
        if let copy = mirror(link.chat) { return (.mirror(link.chat), copy.chat) }
        return nil
    }

    /// A mirrored chat's row.
    public func mirror(_ chat: String) -> MirroredChat? {
        mirrors.rows.first { $0.chat.id == chat }
    }

    /// Whether a mirror's owner shows its chats here now: paired, online,
    /// and it lets this Mac in.
    func isCurrent(owner: String) -> Bool {
        device(owner)?.isCurrent ?? false
    }

    /// The commands the user runs on a device; none once it isn't paired.
    func commands(on place: Place) -> Commands? {
        switch place {
        case .mac: commands
        case .device(let id): device(id)?.commands
        }
    }

    private func commands(on target: ChatTarget) -> Commands? {
        switch target {
        case .mac: commands
        case .device(let remote): devices.first { $0.remote === remote }?.commands
        }
    }

    /// Those of the device that has the chat, also for a copy of it.
    func commands(of chat: PlacedChat) -> Commands? {
        commands(on: chat.mirror.map { .device($0.owner) } ?? chat.place)
    }

    /// How much this Mac sees of a mirror's owner.
    func reach(owner: String) -> DeviceReach {
        device(owner)?.reach ?? .offline
    }

    /// A mirror's owner by name: the name it gives itself while it's
    /// online here, else the one its copy carries (an offline device's row
    /// may only know its ID).
    func ownerName(of mirror: MirroredChat) -> String {
        if let device = device(mirror.owner), device.isOnline || mirror.ownerName.isEmpty {
            return device.name
        }
        return mirror.ownerName.isEmpty ? "Another device" : mirror.ownerName
    }

    /// The name of any device, also one this Mac isn't paired with.
    func ownerName(ofDevice id: String) -> String {
        if let device = device(id) { return device.name }
        let name = mirrors.rows.first { $0.owner == id && !$0.ownerName.isEmpty }?.ownerName
        return name ?? "Another device (\(id.prefix(8)))"
    }

    /// What happens to the selected chat when its row changes.
    enum Follow: Equatable {
        case stay
        case go(SidebarSelection)
        /// The copy is gone and the chat isn't here (yet): a Move's arrival
        /// may still be on its way, so look again shortly.
        case recheck
    }

    /// Keeps the selection on the row the sidebar shows for its chat: the
    /// copy while the device that runs it is offline, the live chat once
    /// it's back or once it moved to this Mac (chat.md, "Sidebar").
    static func follow(
        _ selection: SidebarSelection, here: Bool, copy: MirroredChat?,
        online: (String) -> Bool, liveOn: (String) -> Bool
    ) -> Follow {
        switch selection {
        case .mirror(let id):
            if here { return .go(.chat(id, on: .mac)) }
            guard let copy else { return .recheck }
            if online(copy.owner), liveOn(copy.owner) { return .go(.chat(id, on: .device(copy.owner))) }
            return .stay
        case .chat(let id, .device(let device)):
            if !online(device), copy != nil { return .go(.mirror(id)) }
            return .stay
        default:
            return .stay
        }
    }

    private func followSelection() {
        let id: String
        switch selection {
        case .mirror(let chat), .chat(let chat, _): id = chat
        case .newSubchat(let parent, let place) where summary(of: parent, on: place) == nil:
            // It moved, or it is gone; what is written stays with it.
            if case .chat(_, let now)? = find(chat: parent)?.selection {
                select(.newSubchat(of: parent, on: now))
            } else {
                // While it moves, its new row may come a moment later.
                let stale = selection
                Task {
                    try? await Task.sleep(for: .seconds(2))
                    guard selection == stale, summary(of: parent, on: place) == nil else { return }
                    if case .chat(_, let now)? = find(chat: parent)?.selection {
                        select(.newSubchat(of: parent, on: now))
                    } else {
                        select(.newChat(project: nil))
                    }
                }
            }
            return
        default: return
        }
        let decision = Self.follow(
            selection, here: summary(of: id, on: .mac) != nil, copy: mirror(id),
            online: { [self] in isCurrent(owner: $0) },
            liveOn: { [self] in summary(of: id, on: .device($0)) != nil })
        switch decision {
        case .stay: break
        case .go(let next): show(next)
        case .recheck:
            let stale = selection
            Task {
                try? await Task.sleep(for: .seconds(2))
                guard selection == stale else { return }
                if summary(of: id, on: .mac) != nil {
                    show(.chat(id, on: .mac))
                } else if mirror(id) == nil {
                    show(.newChat(project: nil))
                }
            }
        }
    }

    /// Starts a chat here from the mirror of a chat whose device is
    /// offline, and shows it. The original stays where it is.
    func continueHere(_ mirror: MirroredChat) async {
        do {
            let id = try await core.continueFromMirror(chatId: mirror.chat.id)
            for _ in 0..<50 where summary(of: id, on: .mac) == nil {
                try? await Task.sleep(for: .milliseconds(20))
            }
            select(.chat(id, on: .mac))
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Sets which devices keep copies of the project's chats (replicated).
    func setMirrors(_ mirrors: ProjectMirrors, for project: String) {
        perform { try await $0.setProjectMirrors(projectId: project, mirrors: mirrors) }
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

    /// "this Mac" in the middle of a sentence.
    func nameInSentence(of place: Place) -> String { place == .mac ? "this Mac" : name(of: place) }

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
        let others = devices.filter { $0.takesChats && $0.folder(for: project) != nil }
            .map { Place.device($0.id) }
        return Self.places(macHasFolder: macFolder, isGeneral: general, others: others)
    }

    static func places(macHasFolder: Bool, isGeneral: Bool, others: [Place]) -> [Place] {
        if macHasFolder || isGeneral || others.isEmpty { return [.mac] + others }
        return others
    }

    func openMatch(_ placed: PlacedChat, seq: UInt64?) {
        select(placed.selection)
        guard let seq, let openChat, openChat.id == placed.chat.id else { return }
        find.open(openChat)
        find.toolOutput = search.toolOutput
        find.thinking = search.thinking
        find.names = search.names
        find.query = search.query
        find.jump(seq)
    }

    /// Shows a chat, a new-chat composer, the activity log, the devices or the settings.
    /// Back from Settings to what was open before, or to a new chat when
    /// that is gone.
    func leaveSettings() {
        select(isGone(beforeSettings) ? .newChat(project: nil) : beforeSettings)
    }

    /// The sidebar's Memory, Activity and Settings buttons are toggles:
    /// pressing the open one again leads back to the chats, to the one that
    /// was open last, or to a new chat when that is gone.
    func toggle(_ page: SidebarSelection) {
        let open = page.isSettings ? selection.isSettings : selection == page
        guard open, !page.isChat else { return select(page) }
        leavePage()
    }

    /// Back to the chat that was open last.
    func leavePage() {
        select(isGone(lastChat) ? .newChat(project: nil) : lastChat)
    }

    /// A chat that was deleted or whose device is no longer paired.
    private func isGone(_ selection: SidebarSelection) -> Bool {
        switch selection {
        case .chat(let id, let place): summary(of: id, on: place) == nil
        case .mirror(let id): mirror(id) == nil
        case .project(let id): projects.hasLoaded && !projects.rows.contains { $0.id == id }
        case .newSubchat(let parent, let place): summary(of: parent, on: place) == nil
        case .newChat, .activity, .memory, .devices, .settings, .newProject: false
        }
    }

    public func select(_ selection: SidebarSelection) {
        // The user went elsewhere: a pressed notification that still waits
        // for its device must not take them away later.
        opening = nil
        show(selection)
    }

    private func show(_ selection: SidebarSelection) {
        guard selection != self.selection else { return }
        find.close()
        drafts.flush()
        if selection.isSettings, !self.selection.isSettings { beforeSettings = self.selection }
        self.selection = selection
        if selection.isChat { lastChat = selection }
        attachmentPreview = nil
        if let changes, !changes.stays(with: selection) { closeChanges() }
        let previous = openChat
        openChat = nil
        if let previous { Task { await previous.close() } }
        if let previous = subchats { Task { await previous.close() } }
        subchats = nil
        if case .mirror(let id) = selection {
            do {
                let owner = mirror(id)?.owner
                openChat = try OpenChat(
                    id: id, place: owner.map { .device($0) } ?? .mac, target: .mac(core),
                    actions: mirrorTranscriptActions(owner: owner.map { name(of: .device($0)) }),
                    panels: panelMemory(selection), mirror: true)
            } catch {
                lastError = Self.describe(error)
            }
            return
        }
        guard case .chat(let id, let place) = selection else { return }
        do {
            guard let target = target(place) else { throw CoreError.NotFound(message: "That device isn't paired anymore.") }
            openChat = try OpenChat(
                id: id, place: place, target: target, actions: transcriptActions(target, chat: id), panels: panelMemory(selection))
            subchats = Subchats(parent: id)
            followSubchats()
        } catch {
            lastError = Self.describe(error)
        }
        markOpenChatSeen()
    }

    func panelMemory(_ chat: SidebarSelection) -> PanelMemory {
        if let kept = panelMemories[chat] { return kept }
        let new = PanelMemory()
        panelMemories[chat] = new
        return new
    }

    func target(_ place: Place) -> ChatTarget? {
        switch place {
        case .mac: .mac(core)
        case .device(let id): device(id).map { .device($0.remote) }
        }
    }

    /// The chat the user looks at posts no notifications: one of this Mac's
    /// own, open while the app is in front.
    private func tellNotifier() {
        let chat = openChat.flatMap { $0.place == .mac && NSApp?.isActive == true ? $0.id : nil }
        notifier.looking(at: chat)
    }

    /// The open chat counts as seen while it's on screen.
    private func markOpenChatSeen() {
        guard let chat = openChat,
              summary(of: chat.id, on: chat.place)?.unseen == true
        else { return }
        let id = chat.id
        run(chat.target) { try await $0.markSeen(chat: id) }
    }

    /// Starts a chat with its first message on `place` and shows it, unless
    /// the user went elsewhere meanwhile. What was added to `draft` while it
    /// started goes along into the new chat's field.
    public func startChat(
        in project: String?, on place: Place = .mac, agent: ChatAgent, text: String, mode: ChatMode? = nil,
        worktree: Bool = false, attachments: [String] = [], model: String? = nil, effort: String? = nil,
        account: String? = nil
    ) async -> Bool {
        await startChat(
            from: nil, in: project, on: place, agent: agent, text: text, mode: mode, worktree: worktree,
            attachments: attachments, model: model, effort: effort, account: account)
    }

    func startChat(
        from draft: Draft?, in project: String?, on place: Place, agent: ChatAgent, text: String, mode: ChatMode?,
        openFullAccess: Bool = false, worktree: Bool, attachments: [String], model: String?, effort: String?, account: String?,
        parent: String? = nil, shown: SidebarSelection? = nil
    ) async -> Bool {
        guard let project = project ?? generalProjectId, let target = target(place) else { return false }
        // What the user looked at when they pressed Send, which with a
        // recording is earlier than this.
        let from = shown ?? selection
        do {
            let id = try await target.startChat(
                project: project, agent: agent, text: text, mode: mode, worktree: worktree, attachments: attachments,
                model: model, effort: effort, account: account, parent: parent)
            draft?.sent(text, attachments: attachments)
            if parent == nil, let picked = draft?.pick.choice, picked.agent == agent {
                await remember(
                    ModelChoice(agent: agent, model: model ?? "", effort: effort ?? "", account: account),
                    in: project, on: place)
            }
            // It started with the usual limit, which stays if this fails.
            if openFullAccess {
                do { try await target.setFullAccess(chat: id, open: true) } catch { lastError = Self.describe(error) }
            }
            if selection == from {
                if let draft { drafts.move(draft, to: .chat(id: id)) }
                select(.chat(id, on: place))
            }
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// The limits of the account `agent` uses on `place`, once it reported any.
    func usage(of agent: ChatAgent, account: String? = nil, on place: Place) -> AgentUsage? {
        let all = switch place {
        case .mac: usage
        case .device(let id): device(id)?.details?.usage ?? []
        }
        return all.first { $0.agent == agent && $0.account == account }
    }

    /// The mode new chats on `agent` start in; local models have their own.
    func projectMode(in project: String?, on place: Place, agent: ChatAgent? = nil) -> ChatMode? {
        guard let id = project ?? generalProjectId else { return nil }
        let row = switch place {
        case .mac: projects.rows.first { $0.id == id }
        case .device(let deviceID): device(deviceID)?.projects.rows.first { $0.id == id }
        }
        return agent == .pi ? row?.localMode ?? row.map { _ in .ask } : row?.mode
    }

    /// How long Full access lasts with a limit, by the settings of `place`.
    func fullAccessMinutes(in project: String?, on place: Place) -> Int {
        let rows = switch place {
        case .mac: projects.rows
        case .device(let id): device(id)?.projects.rows ?? []
        }
        let row = rows.first { $0.id == (project ?? generalProjectId) }
        return row?.fullAccessMinutes.map(Int.init) ?? 60
    }

    /// Asks the core to check this Mac's CLIs (it does at most every half
    /// minute). What it finds arrives with the accounts (`agents`).
    func refreshSignIn() async {
        _ = try? await core.signInStates()
    }

    /// Shows the lists the core has, then asks it to read them again where
    /// a CLI changed since.
    func loadLocalModelWarning() async {
        showsLocalModelWarning = (try? await core.localModelWarningUnread()) ?? false
    }

    func readLocalModelWarning() {
        showsLocalModelWarning = false
        run(.mac(core)) { target in
            guard case .mac(let core) = target else { return }
            try await core.localModelWarningRead()
        }
    }

    func loadAgentModels() async {
        guard !modelsLoaded else { return }
        modelsLoaded = true
        for agent in ChatAgent.all {
            if let stored = try? await core.agentModels(agent: agent) { agentModels[agent] = stored }
        }
        for agent in ChatAgent.all {
            if let fresh = try? await core.refreshAgentModels(agent: agent) { agentModels[agent] = fresh }
        }
        await loadModelNotes()
    }

    /// Asked again when the picker opens: the other devices' reports change.
    func loadModelNotes() async {
        for agent in ChatAgent.all {
            let notes = (try? await core.modelUpdateNotes(agent: agent)) ?? []
            if modelNotes[agent] != notes { modelNotes[agent] = notes }
        }
    }

    func modelNotes(on place: Place) -> [ChatAgent: [String]] {
        switch place {
        case .mac: modelNotes
        case .device(let id): device(id)?.modelNotes ?? [:]
        }
    }

    /// The open chat stays on its model's version (#637).
    func keepModel(for chat: OpenChat) async {
        do {
            try await chat.target.keepModel(chat: chat.id)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// The models each agent offers on `place` where no account is named:
    /// its main account's, else this Mac's lists or the ones a paired device
    /// last reported.
    func agentModels(on place: Place) -> [ChatAgent: [ChatModel]] {
        if let accounts = accounts(on: place), !accounts.isEmpty {
            return Dictionary(accounts.map { ($0.agent, $0.models) }) { main, _ in main }
        }
        return switch place {
        case .mac: agentModels
        case .device(let id): device(id)?.agentModels ?? [:]
        }
    }

    /// The models `account` offers on `place`: only its own list, where the
    /// device's accounts are known.
    func models(of agent: ChatAgent, account: String?, on place: Place) -> [ChatModel] {
        guard let accounts = accounts(on: place), !accounts.isEmpty else { return agentModels(on: place)[agent] ?? [] }
        return accounts.first { $0.id == account ?? agent.backend }?.models ?? []
    }

    /// The model and effort new chats in the project start with, from
    /// this Mac's settings: the project's own, else its last choice.
    func newChatModel(in project: String?) async -> ModelChoice? {
        guard let id = project ?? generalProjectId,
              let defaults = try? await core.newChatDefaults(projectId: id)
        else { return nil }
        let used = defaults.elsewhere.map {
            ModelChoice(agent: ChatAgent(kind: $0.agent), model: "", effort: "", account: $0.account)
        }
        if usedElsewhere[id] != used { usedElsewhere[id] = used }
        return ModelChoice(
            agent: ChatAgent(kind: defaults.agent), model: defaults.model, effort: defaults.effort,
            account: defaults.account)
    }

    /// Reads that for a new chat in the project.
    func loadNewChatDefault(for project: String?) async {
        guard let id = project ?? generalProjectId else { return }
        guard let choice = await newChatModel(in: id) else {
            if !Task.isCancelled, newChatDefaults[id] == nil {
                lastError = "The default agent for new chats can't be read. Choose a model to go on."
            }
            return
        }
        useNewChatDefault(choice, in: id)
    }

    func useNewChatDefault(_ choice: ModelChoice, in id: String) {
        guard newChatDefaults[id] != choice else { return }
        let draft = drafts[.newChat(project: id == generalProjectId ? nil : id)]
        draft.pick = keptPick(draft)
        newChatDefaults[id] = choice
        // Which of them it is written for is saved with it.
        if draft.hasText || !draft.staged.isEmpty { drafts.changed(draft) }
    }

    /// The draft's pick. What was written for a local model as the default
    /// stays with it: no cloud agent gets it because the default changed.
    /// The same for a subchat of a chat on a local model.
    func keptPick(_ draft: Draft) -> NewChatPick {
        if case .newSubchat(let id) = draft.place {
            guard draft.pick.choice == nil, draft.hasText || !draft.staged.isEmpty, let parent = find(chat: id),
                  parent.chat.agent == .pi
            else { return draft.pick }
            // A copy stands for the chat on its own device, which is away.
            let place: Place
            if case .chat(_, let on) = parent.selection {
                place = on
            } else if let copy = mirror(id) {
                place = .device(copy.owner)
            } else {
                return draft.pick
            }
            var pick = draft.pick
            pick.pick(Self.localChoice(of: parent.chat, lastKnown: summary(of: id, on: place)), on: place)
            return pick
        }
        guard case .newChat(let project) = draft.place, draft.pick.choice == nil,
            draft.hasText || !draft.staged.isEmpty,
            let standard = newChatDefault(for: project), standard.agent == .pi
        else { return draft.pick }
        let place = newChatPlace(draft.pick, in: project)
        let shown = newChoice(draft.pick, standard: standard, on: place)
        var pick = draft.pick
        if shown.agent == .pi { pick.pick(shown, on: place) }
        return pick
    }

    /// `nil` while it isn't known.
    func newChatDefault(for project: String?) -> ModelChoice? {
        (project ?? generalProjectId).flatMap { newChatDefaults[$0] }
    }

    /// The same for a chat on `place`: another device may have the account
    /// last used, where this Mac goes on with one of its own.
    func newChatDefault(for project: String?, on place: Place) -> ModelChoice? {
        let used = place == .mac ? nil : (project ?? generalProjectId).flatMap { usedElsewhere[$0] }
        return used ?? newChatDefault(for: project)
    }

    /// The user picked this for a chat on another device, which remembers it
    /// for its own; the project's next new chat here starts with it too.
    /// `row`: the chat as it was. With the same model only its effort was
    /// chosen, not the version it may have been kept on (#637).
    func remember(_ choice: ModelChoice, in project: String, on place: Place, instead row: ChatSummary? = nil) async {
        guard place != .mac else { return }
        if let row, row.agent == choice.agent, row.model == choice.model,
           choice.backend == row.account ?? choice.agent.backend {
            try? await core.rememberChatChoice(projectId: project, settingId: "chats.effort", value: choice.effort)
            return
        }
        // Only for later: the chat has it already.
        try? await core.rememberChatChoice(projectId: project, settingId: "chats.agent", value: choice.backend)
        try? await core.rememberChatChoice(projectId: project, settingId: "chats.model", value: choice.model)
        try? await core.rememberChatChoice(projectId: project, settingId: "chats.effort", value: choice.effort)
    }

    /// The agent, model and effort from the chat's next turn; another
    /// agent there catches up on what it missed (#282). False when it was
    /// refused (the reason is in `lastError`): the chat stays on what it has.
    @discardableResult
    func setModel(_ choice: ModelChoice, for chat: OpenChat) async -> Bool {
        let row = summary(of: chat.id, on: chat.place)
        do {
            try await chat.target.setAgent(
                chat: chat.id, agent: choice.agent, model: choice.model, effort: choice.effort,
                account: choice.account)
            if let row, row.agent != choice.agent || row.model != choice.model {
                contextSizes.changed(chat.id, working: row.state == .running || row.state == .needsYou)
            }
            // What a subchat runs on is for its own task.
            if let row, row.parent == nil {
                await remember(choice, in: row.projectId, on: chat.place, instead: row)
            }
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// Add an Hour to the chat's Full access (DS8).
    func addFullAccessHour(for chat: OpenChat) async {
        do {
            try await chat.target.addFullAccessHour(chat: chat.id)
        } catch {
            lastError = Self.describe(error)
        }
    }

    func setMode(_ choice: ModeChoice, for chat: OpenChat) async {
        do {
            switch choice {
            case .mode(let mode): try await chat.target.setMode(chat: chat.id, mode: mode)
            case .fullAccess(let open): try await chat.target.setFullAccess(chat: chat.id, open: open)
            }
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Ends the chat's work on one of the user's servers.
    func endServer(_ server: String, for chat: OpenChat) async {
        do {
            try await chat.target.endServer(chat: chat.id, server: server)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// A local model's agent leaves the sandbox, or comes back into it.
    func setLeavesSandbox(_ leaves: Bool, for chat: OpenChat) async {
        do {
            try await chat.target.setLeavesSandbox(chat: chat.id, leaves: leaves)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Back to the mode the chat had before Full access.
    func endFullAccess(for chat: OpenChat) async {
        do {
            try await chat.target.endFullAccess(chat: chat.id)
        } catch {
            lastError = Self.describe(error)
        }
    }

    func rename(_ chat: String, on place: Place, title: String) {
        guard let target = target(place) else { return }
        run(target) { try await $0.rename(chat: chat, title: title) }
    }

    /// The user lets cloud models read a restricted chat, after the warning.
    func liftRestriction(_ chat: String, on place: Place) {
        guard let target = target(place) else { return }
        run(target) { try await $0.liftRestriction(chat: chat) }
    }

    func setGlyph(_ glyph: String, for chat: String, on place: Place) {
        guard let target = target(place) else { return }
        run(target) { try await $0.setGlyph(chat: chat, glyph: glyph) }
    }

    /// Opens the chat and its Move sheet for `destination`.
    func requestMove(_ chat: String, from place: Place, to destination: Place) {
        select(.chat(chat, on: place))
        pendingMove = destination
    }

    func setArchived(_ archived: Bool, for chat: String, on place: Place) {
        guard let target = target(place) else { return }
        let hadWorktree = place == .mac && summary(of: chat, on: place)?.worktree != nil
        if !archived { keptWorktrees[chat] = nil }
        Task {
            do {
                try await target.setArchived(chat: chat, archived: archived)
            } catch {
                lastError = Self.describe(error)
                return
            }
            // Archiving removes a worktree only when nothing would be lost;
            // say why it stayed.
            guard archived, hadWorktree else { return }
            if case .needsConfirmation(let reason) = try? await core.removeChatWorktree(chatId: chat, confirmed: false) {
                keptWorktrees[chat] = reason
            }
            refreshUnownedWorktrees()
        }
    }

    // MARK: Git (chats on this Mac)

    /// Why an archived chat's worktree stayed, by chat.
    var keptWorktrees: [String: String] = [:]

    /// Removes an archived chat's worktree although it has work only it
    /// holds; its branch stays.
    func removeWorktree(of chat: String) {
        Task {
            do {
                _ = try await core.removeChatWorktree(chatId: chat, confirmed: true)
                keptWorktrees[chat] = nil
                refreshUnownedWorktrees()
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    func recreateWorktree(of chat: String, on place: Place) {
        guard let git = git(on: place) else { return }
        perform { _ in try await git.recreateWorktree(chatId: chat) }
    }

    /// The Changes view of the open chat. It stays while the chat's device is
    /// away and its copy is open: an action goes on there, and its result and
    /// the message being written belong to the chat.
    private(set) var changes: ChangesModel?
    /// The Changes view instead of the chat.
    var showsChanges: Bool {
        get { changes != nil && changesInFront }
        set {
            if newValue, changes == nil, let chat = openChat, let git = git(on: chat.place) {
                changes = ChangesModel(chat: chat.id, place: chat.place, core: git)
            }
            changesInFront = newValue
        }
    }
    private var changesInFront = false

    private func closeChanges() {
        changes = nil
        changesInFront = false
    }

    /// What runs git for the chats on `place`.
    func git(on place: Place) -> (any ChatGit)? {
        switch target(place) {
        case .mac(let core): core
        case .device(let remote): remote
        case nil: nil
        }
    }

    /// The composer's default for "Work in a worktree": on while another chat
    /// works in the project's folder there.
    func suggestsWorktree(in project: String, on place: Place) async -> Bool {
        guard let id = place.deviceId else { return (try? await core.suggestsWorktree(projectId: project)) ?? false }
        return device(id)?.chats.rows.contains {
            $0.worksInFolder(of: project)
        } == true
    }

    /// Where the project's worktrees go; `nil` sets the default back.
    func setWorktreeFolder(_ folder: String?, for project: String) {
        perform { try await $0.setProjectWorktreeRoot(projectId: project, folder: folder) }
    }

    /// Aitvaras worktrees no chat uses, by git project, for its menu.
    var unownedWorktrees: [String: [String]] = [:]

    func refreshUnownedWorktrees() {
        let projects = projects.rows.filter { $0.storage == .git }.map(\.id)
        let core = core
        Task {
            var found: [String: [String]] = [:]
            for project in projects {
                found[project] = (try? await core.unownedWorktrees(projectId: project)) ?? []
            }
            unownedWorktrees = found
        }
    }

    // MARK: Drafts

    /// The message being written in the chat that is open, or was last.
    /// The same one while the chat shows as a copy or moves to another
    /// device.
    var draft: Draft { drafts[draftPlace] }

    var draftPlace: DraftPlace {
        switch lastChat {
        case .chat(let id, _), .mirror(let id): .chat(id: id)
        case .newChat(let project): .newChat(project: project == generalProjectId ? nil : project)
        case .newSubchat(let parent, _): .newSubchat(parent: parent)
        default: .newChat(project: nil)
        }
    }

    // MARK: Attachments

    /// Stages files for the message in `draft` (copied now, so they may
    /// change afterwards).
    func attach(files: [URL], to draft: Draft) {
        let core = core
        for url in files {
            stage(name: url.lastPathComponent, in: draft) { try await Self.stage(file: url, core: core) }
        }
    }

    /// Stages a pasted picture.
    func attach(picture png: Data, to draft: Draft) {
        let core = core
        let name = "Pasted image.png"
        stage(name: name, in: draft) { try await core.stageAttachmentData(name: name, data: png) }
    }

    func removeStaged(_ id: UUID) {
        let draft = draft
        guard let index = draft.staged.firstIndex(where: { $0.id == id }) else { return }
        let removed = draft.staged.remove(at: index)
        if let view = removed.core {
            let core = core
            Task { try? await core.discardAttachment(id: view.id) }
        }
    }

    /// Opens a file the open chat names in Quick Look, once the core has
    /// found it is a file in the chat's folder on this Mac. Copies of
    /// chats and chats on other devices have no file here.
    func preview(file path: String) {
        guard let chat = openChat, chat.place == .mac, !chat.isMirror else { return }
        let core = core
        Task { [weak self, weak chat] in
            guard let chat, let found = try? await core.chatFile(chatId: chat.id, path: path) else { return }
            guard let self, self.openChat === chat else { return }
            self.attachmentPreview = URL(filePath: found)
        }
    }

    /// Opens a staged file in Quick Look.
    func preview(staged id: UUID) {
        guard let path = draft.staged.first(where: { $0.id == id })?.core?.path else { return }
        attachmentPreview = URL(filePath: path)
    }

    private func stage(
        name: String, in draft: Draft, _ work: @escaping @Sendable () async throws -> AttachmentView
    ) {
        let item = StagedAttachment(name: name, state: .staging)
        draft.current.staged.append(item)
        Task {
            let state: StagedAttachment.State
            do {
                state = .ready(try await work())
            } catch {
                state = .refused(Self.describe(error))
            }
            if let draft = drafts.holding(item.id), let index = draft.staged.firstIndex(where: { $0.id == item.id }) {
                draft.staged[index].state = state
            } else if case .ready(let view) = state {
                // Removed while it was being added.
                try? await core.discardAttachment(id: view.id)
            }
        }
    }

    /// HEIC and HEIF photos are converted first; the core reads the rest.
    nonisolated static func stage(file url: URL, core: AitvarasCore) async throws -> AttachmentView {
        let head = try await Task.detached(priority: .userInitiated) { () throws -> Data in
            let handle = try FileHandle(forReadingFrom: url)
            defer { try? handle.close() }
            return try handle.read(upToCount: 16) ?? Data()
        }.value
        guard AttachmentConversion.isHEIC(head) else { return try await core.stageAttachment(path: url.path) }
        let name = url.lastPathComponent
        let converted = try await Task.detached(priority: .userInitiated) { () throws -> (data: Data, name: String)? in
            AttachmentConversion.forCore(data: try Data(contentsOf: url), name: name)
        }.value
        guard let converted else { throw AttachmentRefused("\(name) is a HEIC picture that can't be read.") }
        return try await core.stageAttachmentData(name: converted.name, data: converted.data)
    }

    /// Sends a message to the open chat. False when it was refused (the
    /// composer keeps the text).
    public func send(_ text: String, attachments: [String] = []) async -> Bool {
        guard let chat = openChat else { return false }
        return await send(text, attachments: attachments, to: chat)
    }

    /// Sends a message to `chat`, also when another one is open by now.
    func send(_ text: String, attachments: [String], to chat: OpenChat) async -> Bool {
        // The reply streams into view: back to the bottom, following (T2).
        chat.transcript.jumpToLatest()
        do {
            try await chat.target.send(chat: chat.id, text: text, attachments: attachments)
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

    /// Puts text typed elsewhere (an edit of a queued message that ended
    /// under its editor, #463) in front of its chat's draft, so it isn't lost.
    func keepTyped(_ text: String?, in chat: String?) {
        guard let text, let chat else { return }
        drafts[.chat(id: chat)].prepend(text)
    }

    /// One action on the open chat's queue or stopped row. False when it
    /// was refused (the reason is in `lastError`).
    @discardableResult
    public func turn(_ action: TurnAction) async -> Bool {
        guard let chat = openChat else { return false }
        do {
            try await chat.target.turn(chat: chat.id, action: action)
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// Answers the over-budget handover card (#282). Cancel takes the
    /// waiting message out of the queue and puts it back into the editor,
    /// with its attachments where the chat runs on this Mac. Another device
    /// keeps them, and the user hears so (#356).
    public func answerHandover(_ choice: HandoverChoice) async {
        guard let chat = openChat else { return }
        let live = chat.transcript.state.live
        let waiting = live.handover?.card?.queued.flatMap { id in live.queue.first { $0.id == id } }
        do {
            let returned = try await chat.target.answerHandover(chat: chat.id, choice: choice)
            guard choice == .cancel, let text = returned?.text ?? waiting?.text else { return }
            if chat.place != .mac, let files = waiting?.files, files > 0 {
                lastError = Self.filesStayed(files, on: name(of: chat.place))
            }
            let draft = drafts[.chat(id: chat.id)]
            draft.prepend(text)
            for attachment in returned?.attachments ?? [] {
                draft.staged.append(StagedAttachment(name: attachment.name, state: .ready(attachment)))
            }
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// The editor got a message back from `device`, but not its files.
    nonisolated static func filesStayed(_ files: UInt32, on device: String) -> String {
        files == 1
            ? "The message's file stayed on \(device). Add it again to send it."
            : "The message's \(files) files stayed on \(device). Add them again to send them."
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
        let all: [Place] = [.mac] + devices.filter(\.takesChats).map { .device($0.id) }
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
                    if case .chat(chat, _) = selection { show(.chat(chat, on: place)) }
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
    /// run on" device when it is offered, else this Mac with its folder, else
    /// the device the project was created on (projects.md).
    func defaultPlace(for project: String?) -> Place {
        let offered = places(for: project)
        let id = project ?? generalProjectId
        let row = projects.rows.first { $0.id == id }
        if case .device(let device) = row?.runsOn {
            let place = place(ofDevice: device)
            if offered.contains(place) { return place }
        }
        return Self.defaultPlace(
            offered: offered, createdOn: row?.createdOn.map { place(ofDevice: $0) },
            runsAgents: { accounts(on: $0)?.isEmpty != true })
    }

    static func defaultPlace(offered: [Place], createdOn: Place?, runsAgents: (Place) -> Bool) -> Place {
        // A device without agents can't run it.
        let able = offered.filter(runsAgents)
        if !able.contains(.mac), let createdOn, able.contains(createdOn) { return createdOn }
        return able.first ?? offered.first ?? .mac
    }

    private func previewAttachment(seq: UInt64, id: String) {
        guard let chat = openChat else { return }
        Task { [weak self, weak chat] in
            guard let self, let chat else { return }
            do {
                let url = try await chat.target.openAttachment(
                    chat: chat.id, seq: seq, id: id, mirror: chat.isMirror)
                if self.openChat === chat { self.attachmentPreview = url }
            } catch {
                if self.openChat === chat { self.lastError = Self.describe(error) }
            }
        }
    }

    private func openMemoryEditor(_ row: MemoryRow) {
        memory.prepareEditor(row)
        select(.memory)
    }

    private func mirrorTranscriptActions(owner: String?) -> TranscriptActions {
        var actions = TranscriptActions()
        actions.attachmentsOwner = owner ?? "another device"
        actions.openAttachment = { [weak self] seq, id in self?.previewAttachment(seq: seq, id: id) }
        actions.undoMemory = { [weak self] undo in
            self?.memory.undo(memoryId: undo.memoryId, changeId: undo.changeId)
        }
        actions.forgetMemory = { [weak self] row in self?.memory.trash(row) }
        actions.editMemory = { [weak self] row in self?.openMemoryEditor(row) }
        actions.openMemory = { [weak self] in self?.select(.memory) }
        return actions
    }

    /// What the buttons of `chat`'s cards do; without one, the open chat's.
    func transcriptActions(_ target: ChatTarget, chat: String? = nil) -> TranscriptActions {
        TranscriptActions(
            approve: { [weak self] card, forProject in
                self?.run(target) { try await $0.approve(card: card, forProject: forProject) }
            },
            cancelMessage: { [weak self] message in
                guard let self, let id = openChat?.id else { return }
                run(target) { try await $0.cancelMessage(chat: id, message: message) }
            },
            deny: { [weak self] card in
                self?.run(target) { try await $0.deny(card: card) }
            },
            answerPlan: { [weak self] request, approve in
                guard let self, let id = chat ?? openChat?.id else { return }
                run(target) { try await $0.answerPlan(chat: id, request: request, approve: approve) }
            },
            openAttachment: { [weak self] seq, id in self?.previewAttachment(seq: seq, id: id) },
            answerQuestions: { [weak self] request, answers in
                guard let self, let id = chat ?? openChat?.id else { return }
                run(target) { try await $0.answerQuestions(chat: id, request: request, answers: answers) }
            },
            undoMemory: { [weak self] undo in
                // Memories replicate, so this Mac's core takes it back
                // wherever the chat runs.
                self?.memory.undo(memoryId: undo.memoryId, changeId: undo.changeId)
            },
            forgetMemory: { [weak self] row in self?.memory.trash(row) },
            editMemory: { [weak self] row in self?.openMemoryEditor(row) },
            openMemory: { [weak self] in self?.select(.memory) },
            openFile: target.isMac ? { NSWorkspace.shared.open(URL(fileURLWithPath: $0)) } : nil,
            stopAndContinue: { [weak self] in await self?.turn(.stopAndContinue) },
            allowProposalAgain: { [weak self] id, revision in
                self?.run(target) { try await $0.allowProposalAgain(id: id, revision: revision) }
            },
            openChat: { [weak self] in self?.openChat(id: $0) },
            explain: { [weak self] what in
                guard let self, let id = chat ?? openChat?.id, explains(find(chat: id)?.chat.agent) else { return nil }
                let named: ExplainTarget = switch what {
                case .card(let card): .card(card: card)
                case .row(let seq): .row(chat: id, seq: seq)
                }
                return { try await target.explain(named) }
            },
            offer: { [weak self] seq, command in
                guard let self, let id = chat ?? openChat?.id, let commands = commands(on: target) else { return nil }
                return RunOffer(commands: commands, command: SuggestedCommand(chat: id, seq: seq, command: command))
            },
            picture: target.isMac ? nil : { [weak self] seq, picture in
                guard let self, let id = chat ?? openChat?.id else { return nil }
                return PictureOffer(
                    picture: picture, chat: id, seq: seq, shelf: pictures,
                    fetch: { try await target.openPicture(chat: id, seq: seq, picture, asked: $0) },
                    show: { [weak self] in self?.attachmentPreview = URL(filePath: $0) })
            })
    }

    // MARK: Other devices (#146)

    /// Connects to paired devices with this Mac's key from `keys`. A failure (a locked Keychain) shows on the Devices page; local
    /// work never waits for it.
    public func connectDevices(
        keys: DeviceKeyStore, peersFile: URL, name: String, version: String
    ) async {
        guard deviceId == nil, !connectingDevices else { return }
        connectingDevices = true
        defer { connectingDevices = false }
        pendingDevices = PendingDevices(keys: keys, peersFile: peersFile, name: name, version: version)
        // After an update of a self-signed build macOS asks for the login
        // password before the key may be read (D32). Say why first.
        if !keyQuestionExplained, let check = keys as? KeyAccessCheck {
            let access = await Task.detached { check.access() }.value
            if access == .macOSWillAsk {
                devicesProblem = Self.waitingForKey
                deviceKeyNotice = .macOSWillAsk
                return
            }
        }
        (keys as? KeyAccessCheck)?.clearReadFailure()
        do {
            deviceId = try await core.connectDevices(
                keys: keys, peersPath: peersFile.path, deviceName: name, appVersion: version)
            devicesProblem = nil
            deviceKeyNotice = nil
            devicesSubscription = core.subscribeDevices(listener: PatchFeed<DevicesPatch> { [weak self] in
                guard let self else { return }
                for case .reset(let rows) in $0 { showDevices(rows) }
            })
            groupSubscription = core.subscribeGroup(listener: PatchFeed<GroupPatch> { [weak self] in
                guard let self else { return }
                for case .reset(let group) in $0 { show(group) }
            })
        } catch {
            let problem = Self.describe(error)
            devicesProblem = problem
            // The dialog only for a stored key that couldn't be read; other
            // failures stay on Settings > Add device.
            if let check = keys as? KeyAccessCheck, let failure = check.readFailure {
                deviceKeyNotice = .failed(failure)
            }
        }
    }

    /// Whether the device key can be tried again (Continue, Try Again).
    public var canRetryDeviceKey: Bool { deviceId == nil && pendingDevices != nil }

    /// Continue after the explanation, or Try Again after a failed read:
    /// reads the key, and macOS asks for the login password if it has to.
    public func continueWithDeviceKey() async {
        keyQuestionExplained = true
        deviceKeyNotice = nil
        guard let pending = pendingDevices else { return }
        await connectDevices(
            keys: pending.keys, peersFile: pending.peersFile, name: pending.name, version: pending.version)
    }

    /// Later: other devices stay unreachable; Settings > Add device can
    /// continue.
    public func postponeDeviceKey() {
        deviceKeyNotice = nil
    }

    static let waitingForKey =
        "macOS asks for your login password before this version may use its device key."

    private func showDevices(_ rows: [DeviceRow]) {
        var next: [PairedDevice] = []
        for row in rows {
            if let known = device(row.id) {
                known.update(row)
                next.append(known)
            } else if let remote = try? core.device(device: row.id) {
                let device = PairedDevice(row: row, remote: remote) { [weak self] in self?.lastError = Self.describe($0) }
                device.onChange = { [weak self] in
                    self?.followAsks()
                    self?.markOpenChatSeen()
                    self?.followSelection()
                    self?.followNotice()
                }
                device.onNews = { [weak self, weak device] change in
                    guard let self, let device else { return }
                    if change.standing {
                        // What an earlier run of the app posted.
                        notifier.withdrawOthers(
                            prefix: ChatNotices.prefix(device.id),
                            keeping: Set(device.chats.rows.filter { $0.state == .needsYou || $0.unseen }
                                .map { ChatNotices.prefix(device.id) + $0.id }))
                    }
                    notices.tell(device.id, name: device.name, change)
                }
                next.append(device)
            }
        }
        let gone = devices.filter { old in !next.contains { $0 === old } }
        devices = next
        followSubchats()
        followAsks()
        followSelection()
        for device in gone {
            if openChat?.place == .device(device.id) { show(.devices) }
            if deviceLog?.device === device { showLog(of: nil) }
            notices.forget(device.id)
            notifier.withdrawOthers(prefix: ChatNotices.prefix(device.id), keeping: [])
            Task { await device.close() }
        }
    }

    private func show(_ group: GroupView) {
        let before = Set(self.group.waiting.map(\.id))
        self.group = group
        groupRead = true
        if !group.pairingOpen { pairingOffer = nil }
        // Answered, here or on another device: its notification is stale.
        let answered = before.subtracting(group.waiting.map(\.id))
        notifier.withdraw(answered.map { "device-waiting-\($0)" })
        followAsks()
    }

    /// The notifications of the requests in `accessAsks`.
    @ObservationIgnored private var shownAsks: Set<String> = []
    /// The devices whose requests were read since the start.
    @ObservationIgnored private var askedOnce: Set<String> = []
    @ObservationIgnored private var groupRead = false

    /// The waiting devices the user can let in on this Mac.
    public var devicesToLetIn: [WaitingDevice] { group.waiting.filter(\.canApprove) }

    /// Asks for Touch ID or the password. False says why in `lastError`,
    /// unless the user just closed it.
    func confirmed(_ reason: String) async -> Bool {
        switch await userCheck.confirm(reason) {
        case .confirmed: return true
        case .cancelled: return false
        case .failed(let message):
            lastError = message
            return false
        }
    }

    public enum PairResult { case paired, failed, cancelled }

    /// Pairs with the device that showed `link` (`aitvarasd pair` prints
    /// one), after the system's user check. One of the two may still have
    /// to wait for the user's OK on another device (`group`).
    @discardableResult
    public func pair(link: String) async -> PairResult {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !link.isEmpty else { return .cancelled }
        guard deviceId != nil else {
            lastError = devicesProblem ?? "This Mac isn't connected to other devices yet."
            return .failed
        }
        guard await confirmed("pair this Mac with another device") else { return .cancelled }
        // A removed Mac comes back with a new key, and so a new id.
        defer { deviceId = core.deviceId() }
        do {
            _ = try await core.pair(link: link)
            return .paired
        } catch {
            lastError = Self.describe(error)
            return .failed
        }
    }

    /// Shows a pairing link on this Mac, after the system's user check.
    public func showPairingLink() async {
        guard await confirmed("show a link that adds a device") else { return }
        defer { deviceId = core.deviceId() }
        do {
            pairingOffer = try await core.openPairing()
        } catch {
            lastError = Self.describe(error)
        }
    }

    public func hidePairingLink() {
        pairingOffer = nil
        core.closePairing()
    }

    /// The user's OK for a waiting device, as its card shows it, after the
    /// system's user check. The core refuses it if the device changed since.
    public func letIn(_ device: WaitingDevice) async {
        let name = device.name.isEmpty ? "a device" : "“\(device.name)”"
        guard await confirmed("let \(name) join your devices") else { return }
        do {
            _ = try await core.approveDevice(device: device.id, hasScreen: device.hasScreen)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Turns a waiting device down, for good: to try again it needs a new
    /// key and a new link. Needs no check, like any removal.
    public func turnDown(_ device: WaitingDevice) async {
        do {
            try await core.unpair(device: device.id)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// Stop Waiting: this Mac no longer waits for the user's OK. It forgets
    /// the devices it paired with, here only; the user's other devices aren't
    /// told. The core refuses it unless this Mac waits.
    public func stopWaiting() async {
        do {
            try await core.stopWaiting()
        } catch {
            lastError = Self.describe(error)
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

    /// The sign-ins `place` keeps, oldest first.
    func logins(on place: Place) -> [LoginRow] {
        place.deviceId == nil ? agents?.logins ?? [] : place.deviceId.flatMap(device)?.details?.logins ?? []
    }

    /// Signs an account of `cli` in on `place`. On another device its
    /// approval card shows in its row; nothing runs there until it's
    /// approved. What goes wrong shows in that row, too.
    func signIn(_ cli: SignInCli, account: String? = nil, on place: Place) {
        let spot = SignInSpot(place: place, cli: cli, account: account)
        guard signInsStarting.insert(spot).inserted else { return }
        signInProblems[spot] = nil
        let core = core
        let device = place.deviceId.flatMap(device)
        let last = logins(on: place).last(where: spot.isSigned(by:))?.id
        Task {
            defer { signInsStarting.remove(spot) }
            do {
                if let device {
                    device.remember(login: try await device.remote.startLogin(cli: cli, account: account))
                } else {
                    _ = try await core.startLogin(cli: cli, account: account)
                }
            } catch {
                signInProblems[spot] = SignInProblem(text: Self.describe(error), after: last)
            }
        }
    }

    /// Opens the sign-in link in the default browser. For a CLI that calls
    /// back to `localhost`, this Mac listens on that port first and relays
    /// the callback; when it can't (the port is taken), the card offers the
    /// code instead. Only `https` links open.
    /// This Mac's own CLIs take the callback themselves.
    func openSignIn(_ login: LoginRow, on place: Place) async {
        guard let link = login.link, let url = URL(string: link), url.scheme == "https" else { return }
        if let device = place.deviceId.flatMap(device), login.relaysCallback, let port = login.callbackPort, !device.relays.relaying.contains(login.id) {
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
    func pasteCode(_ code: String, for login: LoginRow, at spot: SignInSpot) async {
        let code = code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty else { return }
        signInProblems[spot] = nil
        do {
            if let device = spot.place.deviceId.flatMap(device) {
                try await device.remote.pasteLoginCode(login: login.id, code: code)
            } else {
                try await core.pasteLoginCode(login: login.id, code: code)
            }
        } catch {
            signInProblems[spot] = SignInProblem(text: Self.describe(error), login: login.id)
        }
    }

    func cancelSignIn(_ login: LoginRow, at spot: SignInSpot) {
        guard let target = target(spot.place) else { return }
        signInProblems[spot] = nil
        Task {
            do { try await target.cancelLogin(login.id) } catch {
                signInProblems[spot] = SignInProblem(text: Self.describe(error), login: login.id)
            }
        }
    }

    // MARK: Actions

    /// Waiting cards on this Mac and on every paired device.
    public var allApprovals: [PlacedCard] {
        approvals.rows.map { PlacedCard(place: .mac, card: $0, deviceName: nil) }
            + devices.flatMap { device in
                device.waitingCards.map {
                    PlacedCard(place: .device(device.id), card: $0, deviceName: device.name)
                }
            }
    }

    public func approve(_ card: PlacedCard, forProject: Bool) {
        guard let target = target(card.place) else { return }
        let id = card.card.id
        if card.card.conversation && !forProject {
            run(target) { try await $0.approvePair(card: id) }
        } else {
            run(target) { try await $0.approve(card: id, forProject: forProject) }
        }
    }

    /// The answers on a card for servers, by their names.
    func approveServers(_ card: PlacedCard, look: [String], change: [String], always: Bool) {
        guard let target = target(card.place) else { return }
        let id = card.card.id
        run(target) { try await $0.approveServers(card: id, look: look, change: change, always: always) }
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

    /// This Mac's update section, checking the feed again.
    func showOwnUpdate() {
        settings.location = .thisMac
        select(.settings)
        updates.check()
    }

    /// Clears old entries of the log of `place`. The listener gets the card
    /// of that device, which `answerClearing` answers.
    func clearActivity(days: UInt32, on place: Place = .mac, listener: ActivityClearListener) async throws -> UInt64? {
        let removed =
            switch place {
            case .mac: try await core.clearActivity(days: days, listener: listener)
            case .device(let id): try await reached(id).remote.clearActivity(days: days, listener: listener)
            }
        if removed != nil {
            activityRetentionRevision &+= 1
        }
        return removed
    }

    /// Searches the log of `device`, or without one this Mac's.
    public func search(_ query: String, on device: PairedDevice? = nil, limit: UInt32 = 50) async -> ActivitySearch? {
        do {
            return if let device {
                try await device.remote.searchActivity(query: query, limit: limit)
            } else {
                try await core.searchActivity(query: query, limit: limit)
            }
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    func perform(_ action: @escaping @Sendable (AitvarasCore) async throws -> Void) {
        let core = core
        Task {
            do {
                try await action(core)
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    func run(_ target: ChatTarget, _ action: @escaping @Sendable (ChatTarget) async throws -> Void) {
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
        case let refused as AttachmentRefused:
            refused.message
        case CoreError.NotFound(let message), CoreError.AlreadyDecided(let message),
             CoreError.Invalid(let message), CoreError.Storage(let message),
             CoreError.Unreachable(let message), CoreError.GitStateChanged(let message),
             CoreError.NotAllowed(let message):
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
    /// Another device's chat, read-only from the copy kept here.
    case mirror(String)
    /// An empty transcript and a ready composer in a project (General when
    /// `nil`); the first Send creates the chat.
    case newChat(project: String?)
    /// The same for a subchat of a chat, on that chat's device.
    case newSubchat(of: String, on: Place = .mac)
    case activity
    /// The Memory page (D20).
    case memory
    /// Paired devices, pairing, and each device's page and sign-ins.
    case devices
    case settings
    /// A project's page (projects.md): its one place for settings.
    case project(String)
    /// The same page for a project that doesn't exist yet.
    case newProject

    /// Settings, whose pages take the sidebar's place.
    var isSettings: Bool { self == .settings || self == .devices }

    /// A chat, a copy or a new chat: what the sidebar's list leads to.
    var isChat: Bool {
        switch self {
        case .chat, .mirror, .newChat, .newSubchat: true
        case .activity, .memory, .devices, .settings, .project, .newProject: false
        }
    }
}

/// A chat row and the device that runs it.
public struct PlacedChat: Identifiable, Hashable {
    public let place: Place
    public let chat: ChatSummary
    /// Set when the row is a read-only copy of another device's chat.
    public var mirror: MirroredChat?

    public init(place: Place, chat: ChatSummary, mirror: MirroredChat? = nil) {
        self.place = place
        self.chat = chat
        self.mirror = mirror
    }

    public var id: String { "\(mirror == nil ? "" : "mirror:")\(place.deviceId ?? "mac")/\(chat.id)" }

    /// What the sidebar selects for this row.
    public var selection: SidebarSelection {
        mirror == nil ? .chat(chat.id, on: place) : .mirror(chat.id)
    }
}

/// A file that can't be attached, said for the composer.
struct AttachmentRefused: Error {
    let message: String
    init(_ message: String) { self.message = message }
}

/// The device key question in front of the window.
public enum DeviceKeyNotice: Identifiable, Equatable, Sendable {
    /// macOS will ask for the login password when the key is read.
    case macOSWillAsk
    /// Reading the key failed (refused, cancelled, locked).
    case failed(String)

    public var id: String {
        switch self {
        case .macOSWillAsk: "ask"
        case .failed(let message): "failed:\(message)"
        }
    }
}

private struct PendingDevices {
    let keys: DeviceKeyStore
    let peersFile: URL
    let name: String
    let version: String
}
