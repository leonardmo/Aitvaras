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
    public let activity: ActivityListController
    /// The last action that failed, in words for the user.
    public var lastError: String?

    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    @ObservationIgnored private var activitySubscription: WindowScreenSubscription?
    @ObservationIgnored private let firstContentGate = FirstContentGate<Screen>([.projects, .approvals, .activity])
    @ObservationIgnored private let notifier: MacNotifier

    private enum Screen { case projects, approvals, activity }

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
        for subscription in subscriptions { await subscription.close() }
        await activitySubscription?.close()
        subscriptions = []
        activitySubscription = nil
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
