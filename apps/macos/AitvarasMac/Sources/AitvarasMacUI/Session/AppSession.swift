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

    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    @ObservationIgnored private var activitySubscription: WindowScreenSubscription?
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
            NSApp?.dockTile.badgeLabel = now.isEmpty ? nil : "\(now.count)"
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

    private func markLoaded(_ screen: Screen) {
        firstContentGate.markLoaded(screen)
    }

    /// Stops every subscription; no listener runs after this returns.
    public func close() async {
        await openChat?.close()
        openChat = nil
        // Ends the agent CLIs; running turns show as stopped next time.
        await core.shutdown()
        for subscription in subscriptions { await subscription.close() }
        await activitySubscription?.close()
        subscriptions = []
        activitySubscription = nil
    }

    // MARK: Chats

    /// The chats of one project, newest activity first.
    public func chats(in project: String) -> [ChatSummary] {
        chats.rows.filter { $0.projectId == project }
    }

    /// The General project's ID, once the projects have loaded.
    public var generalProjectId: String? {
        projects.rows.first(where: \.isGeneral)?.id
    }

    /// Shows a chat, a new-chat composer, or the activity log.
    public func select(_ selection: SidebarSelection) {
        guard selection != self.selection else { return }
        self.selection = selection
        let previous = openChat
        openChat = nil
        if let previous { Task { await previous.close() } }
        guard case .chat(let id) = selection else { return }
        do {
            openChat = try OpenChat(id: id, core: core, actions: transcriptActions)
        } catch {
            lastError = Self.describe(error)
        }
        markOpenChatSeen()
    }

    /// The open chat counts as seen while it's on screen.
    private func markOpenChatSeen() {
        guard let id = openChat?.id,
              chats.rows.first(where: { $0.id == id })?.unseen == true
        else { return }
        perform { try await $0.markChatSeen(chatId: id) }
    }

    /// Starts a chat with its first message and shows it.
    public func startChat(in project: String?, agent: ChatAgent, text: String) async -> Bool {
        guard let project = project ?? generalProjectId else { return false }
        do {
            let id = try await core.startChat(projectId: project, agent: agent, text: text)
            select(.chat(id))
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// Sends a message to the open chat. False when it was refused (the
    /// composer keeps the text).
    public func send(_ text: String) async -> Bool {
        guard let id = openChat?.id else { return false }
        do {
            try await core.sendMessage(chatId: id, text: text)
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    public func stopOpenChat() {
        guard let id = openChat?.id else { return }
        perform { try await $0.stopChat(chatId: id) }
    }

    /// Sets the folder a project's agents work in on this Mac.
    public func setFolder(_ folder: URL?, for project: String) {
        perform { try await $0.setProjectFolder(projectId: project, folder: folder?.path) }
    }

    private var transcriptActions: TranscriptActions {
        TranscriptActions(
            approve: { [weak self] card, forProject in
                self?.perform { try await $0.approve(cardId: card, forProject: forProject) }
            },
            deny: { [weak self] card in
                self?.perform { try await $0.deny(cardId: card, reason: nil) }
            },
            answerPlan: { [weak self] request, approve in
                guard let self, let id = openChat?.id else { return }
                perform {
                    try await $0.answerPlan(chatId: id, request: request, approve: approve, feedback: nil)
                }
            },
            answerQuestions: { [weak self] request, answers in
                guard let self, let id = openChat?.id else { return }
                perform {
                    try await $0.answerQuestions(chatId: id, request: request, answers: answers)
                }
            })
    }

    // MARK: Actions

    public func approve(_ card: ApprovalCardView, forProject: Bool) {
        perform { try await $0.approve(cardId: card.id, forProject: forProject) }
    }

    public func deny(_ card: ApprovalCardView) {
        perform { try await $0.deny(cardId: card.id, reason: nil) }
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

    static func describe(_ error: Error) -> String {
        switch error {
        case CoreError.NotFound(let message), CoreError.AlreadyDecided(let message),
             CoreError.Invalid(let message), CoreError.Storage(let message):
            message
        default:
            error.localizedDescription
        }
    }
}

/// What the main area shows.
public enum SidebarSelection: Hashable, Sendable {
    case chat(String)
    /// An empty transcript and a ready composer in a project (General when
    /// `nil`); the first Send creates the chat.
    case newChat(project: String?)
    case activity
}
