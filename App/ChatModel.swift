import Foundation
import Observation
import AppKit
import AitvarasCore
import AitvarasAgents
import AitvarasStore
import AitvarasEngines

/// Selection and presentation only. Runs belong to the application manager.
@MainActor @Observable
final class ChatModel {
    let manager: AgentSessionManager
    private let stores: Stores
    let gitActions: AgentGitActionCoordinator
    let forgeActions: AgentForgeActionCoordinator
    let pullRequestWatcher: PullRequestWatcher
    private(set) var pullRequestBinding: AgentPullRequest?
    private(set) var pullRequest: ForgePullRequest?
    private(set) var pullRequestChecks: [ForgeCheck] = []
    private(set) var pullRequestCheckedAt: Date?
    private(set) var pullRequestSignedIn = false
    private(set) var autoFixBusy = false
    private(set) var forgeError: String?
    private(set) var forgeBusy = false
    private(set) var forgeDraft: ForgeRequestDraft?
    private(set) var forgeKind: ForgeKind?
    private(set) var forgeNeedsSignIn = false
    private var forgeRefreshID: UUID?
    let conversationActions: AgentConversationActions
    private(set) var changes: ChangesState?
    private(set) var gitBusy = false
    private(set) var branchStatus: GitBranchStatus?
    private(set) var pushDisabledReason: String? = "Refresh branch status first."
    private(set) var gitError: String?
    private(set) var canDiscardChanges = false
    private let claudeDefaultDirectory: URL
    private let profileBackends: AgentProfileBackends?
    private(set) var providerProfiles: [AgentProviderProfile] = []
    private(set) var claudeProfile = "default"
    private(set) var codexProfile = "default"
    private(set) var inlineChoices: [AgentProviderChoice] = []
    private(set) var profileStatuses: [AgentProviderChoice: AgentStatus] = [:]
    private(set) var profileLimits: [AgentProviderChoice: [AgentRateLimitWindow]] = [:]
    private struct CodexUsageState {
        var balance: CodexUsageResetBalance?
        var message: String?
        var redeeming = false
        var refreshing = false
        var lastAttempt: ContinuousClock.Instant?
        var retryInterval: Duration = .seconds(600)
    }
    private var codexUsage: [AgentProviderChoice: CodexUsageState] = [:]
    @ObservationIgnored private var observedUsage: [UUID: [AgentRateLimitWindow]] = [:]
    static let usageRefreshInterval: Duration = .seconds(600)
    private(set) var profileError: String?
    private(set) var signingInChoice: AgentProviderChoice?
    var choice: AgentProviderChoice { effectiveChoice(provider) }
    var allChoices: [AgentProviderChoice] { providerProfiles.map(\.choice) }
    var hasConfiguredProvider: Bool { allChoices.contains(choice) }

    func effectiveChoice(_ provider: AgentProvider) -> AgentProviderChoice {
        let profile = switch provider {
        case .claude: claudeProfile
        case .codex: codexProfile
        case .copilot, .local: "default"
        }
        return .init(provider: provider, profile: profile)
    }

    private func applyChoice(_ value: AgentProviderChoice, chatID: UUID?) {
        switch value.provider {
        case .claude: claudeProfile = value.profile
        case .codex: codexProfile = value.profile
        case .copilot, .local: break
        }
        selectComposer(chatID, provider: value.provider)
        snapshotInlineChoices()
        syncSelectedStatus()
    }

    func title(_ choice: AgentProviderChoice) -> String {
        providerProfiles.first { $0.choice == choice }?.name ?? choice.provider.displayName
    }
    func statusLabel(_ choice: AgentProviderChoice) -> String {
        guard let status = profileStatuses[choice] else { return "Unknown" }
        if !status.installed { return "Not installed" }
        switch status.authentication {
        case .subscription: return "Signed in"
        case .local: return "Ready"
        case .signedOut: return "Signed out"
        case .unsupported: return choice.provider == .copilot ? "Incompatible CLI" : "Unsupported login"
        case .unavailable: return "Unavailable"
        }
    }
    private func backend(for choice: AgentProviderChoice) -> (any AgentBackend)? {
        if let profileBackends { return try? profileBackends.backend(choice) }
        guard choice.profile == "default" else { return nil }
        return backends[choice.provider]
    }
    func reloadProfiles() {
        do {
            let profiles = try stores.providerProfiles()
            guard providerProfiles != profiles else { return }
            providerProfiles = profiles
            snapshotInlineChoices()
            if let autoContinue { Task { try? await autoContinue.profilesChanged() } }
        } catch { profileError = "Provider profiles could not be loaded." }
    }
    private func syncSelectedStatus() {
        for provider in AgentProvider.allCases {
            let selected = effectiveChoice(provider)
            statuses[provider] = profileStatuses[selected]
            providerLimits[provider] = profileLimits[selected]
        }
    }
    private func snapshotInlineChoices() {
        let recent = (try? stores.value(forKey: "agent.recentProfiles"))
            .flatMap { try? JSONDecoder().decode([String].self, from: Data($0.utf8)) } ?? []
        inlineChoices = AgentProviderChoice.inlineChoices(all: allChoices, recent: recent.compactMap(AgentProviderChoice.init(id:)), selected: choice)
    }

    func addProvider(_ kind: AgentProvider, name: String, useExistingCLI: Bool, defaultModel: String?, defaultEffort: String?) -> Bool {
        profileError = nil
        do {
            let profile = try stores.createProviderProfile(kind: kind, name: name,
                stateDirectory: AitvarasPaths.stateDirectory, claudeDefaultDirectory: claudeDefaultDirectory,
                useExistingCLI: useExistingCLI, defaultModel: defaultModel, defaultEffort: defaultEffort)
            reloadProfiles()
            if chatID == nil && (!hasConfiguredProvider || providerProfiles.count == 1) {
                applyChoice(profile.choice, chatID: nil)
                try? loadSettings()
            }
            Task { await refreshStatus() }
            return true
        } catch {
            profileError = "Provider could not be added."
            return false
        }
    }

    func updateProviderProfile(_ profile: AgentProviderProfile) -> Bool {
        profileError = nil
        do {
            try stores.saveProviderProfile(profile)
            reloadProfiles()
            if chatID == nil && choice == profile.choice {
                settings[settingsKey] = nil
                try? loadSettings()
            }
            return true
        } catch {
            profileError = "Provider settings could not be saved."
            return false
        }
    }

    var canRemoveProvider: Bool { !isBusy && signingIn == nil && !sidebarStates.values.contains(where: \.isRunning)
        && !codexUsage.values.contains(where: \.redeeming) }

    func removeProvider(_ profile: AgentProviderProfile) {
        guard canRemoveProvider else { return }
        profileError = nil
        do {
            try stores.deleteProviderProfile(id: profile.id)
            if let codex = profileBackends?.discard(profile.choice) as? CodexBackend {
                Task { try? await codex.shutdown() }
            }
            profileStatuses[profile.choice] = nil
            profileLimits[profile.choice] = nil
            catalogs[profile.choice] = nil
            modelLoads.removeValue(forKey: profile.choice)?.task.cancel()
            codexUsage[profile.choice] = nil
            reloadProfiles()
            if choice == profile.choice {
                invalidateCommandCatalog()
                invalidatePending()
                dismissSideQuestion()
                if chatID == nil, let remaining = allChoices.first {
                    applyChoice(remaining, chatID: nil)
                    try? loadSettings()
                } else { syncSelectedStatus() }
            }
        } catch { profileError = "Provider could not be removed." }
    }
    func moveProviderProfile(_ profile: AgentProviderProfile, by offset: Int) {
        guard let index = providerProfiles.firstIndex(where: { $0.id == profile.id }),
              providerProfiles.indices.contains(index + offset) else { return }
        profileError = nil
        var ids = providerProfiles.map(\.id)
        ids.swapAt(index, index + offset)
        do { try stores.reorderProviderProfiles(ids: ids); reloadProfiles() }
        catch { profileError = "Providers could not be reordered." }
    }
    private let backends: [AgentProvider: any AgentBackend]
    private let agentSetup: AgentSetupCoordinator?
    private var catalogRevision = UUID()
    private(set) var agentSetupRevision = UUID()
    private(set) var conversationBusy = false
    private(set) var sideQuestionAnswer: String?
    private(set) var sideQuestionVisible = false
    private(set) var sideQuestionBusy = false
    private var sideQuestionTask: Task<Void, Never>?
    private var sideQuestionToken = UUID()
    private let signInCoordinator: ProviderSignIn
    @ObservationIgnored private var selection = ChatSelectionState()
    private var selectionRevision = 0
    private var draftRevision = 0
    private(set) var resourceScope = ChatResourceScope()
    private struct QueueDraftEdit {
        let id: UUID
        let originalDraft: String
        let originalComposition: AgentComposerSelection
        let originalChoice: AgentProviderChoice
        let editingProvider: AgentProvider
    }
    private var queueEdits: [UUID: QueueDraftEdit] = [:]
    /// Editing a sent message in place (#76): chat → message and the draft it replaced.
    private struct MessageEdit { let entry: AgentTranscriptEntry; let originalDraft: String }
    private var messageEdits: [UUID: MessageEdit] = [:]
    private var queueChanges = Set<UUID>()
    private var selectedProjectID: UUID?
    @ObservationIgnored private var hasPendingSend = false
    private(set) var newChatID = UUID()
    var newProjectID: UUID? {
        didSet {
            guard newProjectID != oldValue else { return }
            useWorktree = false
            invalidateCommandCatalog()
            if chatID == nil { loadProjectPermissions() }
        }
    }
    var useWorktree = false
    private(set) var creatingChat = false
    var didCreateChat: ((UUID) -> Void)?
    var activityChanged: (() -> Void)?
    private(set) var sidebarStates: [UUID: ChatState] = [:]
    private(set) var unseenChats: Set<UUID> = []
    private var sidebarTasks: [UUID: Task<Void, Never>] = [:]
    private var visibleChats: [UUID: UUID] = [:]
    private var localAvailable = true
    private var localModelTitle = "Checking model…"

    func markChatOpened(_ id: UUID, clearingManualUnread: Bool = true) {
        guard NSApplication.shared.isActive else { return }
        do {
            try stores.markChatSeen(id, clearingManualUnread: clearingManualUnread)
            if try stores.chatHasUnseenCompletion(id) { unseenChats.insert(id) }
            else { unseenChats.remove(id) }
        } catch { /* Keep the existing indicator when a receipt cannot be saved. */ }
    }

    func loadUnreadStatus(_ ids: [UUID]) {
        for id in ids {
            guard let unread = try? stores.chatHasUnseenCompletion(id) else { continue }
            if unread { unseenChats.insert(id) }
            else { unseenChats.remove(id) }
        }
    }

    func markChatUnread(_ id: UUID) {
        do {
            try stores.markChatUnread(id)
            unseenChats.insert(id)
        } catch {
            self.error = "Chat could not be marked unread."
        }
    }
    func showChat(_ id: UUID?, surface: UUID) {
        visibleChats[surface] = id
        if let id { markChatOpened(id) }
    }
    func sidebarStatus(_ id: UUID) -> ChatSidebarStatus {
        ChatSidebarStatus(sidebarStates[id], unseen: unseenChats.contains(id))
    }
    var needsPerson: Bool { !approvalSuggestions.isEmpty }
    func observeSidebar(_ chats: [WorkspaceChat]) {
        for chat in chats where sidebarTasks[chat.id] == nil {
            let id = chat.id
            if (try? stores.chatHasUnseenCompletion(id)) == true { unseenChats.insert(id) }
            sidebarTasks[id] = Task { [weak self, manager] in
                do {
                    for await value in try await manager.updates(chatID: id) {
                        guard !Task.isCancelled, let self else { return }
                        let previous = self.sidebarStates[id]
                        self.sidebarStates[id] = value
                        if previous?.rateLimits != value.rateLimits { self.recordProfileUsage(value) }
                        if let snapshot = value.agentSetup, previous?.agentSetup != snapshot,
                           let projectID = try? self.stores.agentProjectID(chatID: id),
                           let session = try? self.stores.agentSessions(chatID: id).first(where: { $0.id == value.entries.last?.sessionID && $0.provider == snapshot.provider }) {
                            await self.agentSetup?.report(snapshot, projectID: projectID, directory: URL(fileURLWithPath: session.cwd), revision: value.mcpSetup?.revision, profile: session.providerProfile)
                            self.agentSetupRevision = UUID()
                        }
                        let visible = self.visibleChats.values.contains(id) && NSApplication.shared.isActive
                        if previous == nil || previous?.inputID != value.inputID
                            || previous?.isRunning != value.isRunning || previous?.outcome != value.outcome {
                            if visible { try? self.stores.markChatSeen(id, clearingManualUnread: false) }
                            if let unread = try? self.stores.chatHasUnseenCompletion(id) {
                                if unread { self.unseenChats.insert(id) }
                                else if visible { self.unseenChats.remove(id) }
                            }
                        }
                        if !visible, case .autonomous = value.turnOrigin,
                           previous?.inputID != value.inputID || value.pendingCards.contains(where: { card in
                               previous?.pendingCards.contains(where: { $0.id == card.id }) != true
                           }) || (previous?.isRunning == true && !value.isRunning) {
                            self.unseenChats.insert(id)
                            // Focus holds apply to autonomous chat attention just as
                            // they do to other non-urgent updates.
                            if (try? self.stores.value(forKey: FocusCoach.sessionKey)) != "1" {
                                NotificationRouter.requestedWorkNeedsAttention()
                            }
                        }
                        if let previous, previous.isRunning != value.isRunning || previous.outcome != value.outcome {
                            self.activityChanged?()
                        }
                    }
                } catch { /* A row keeps its saved history if observation fails. */ }
            }
        }
    }
    func prepareNew(projectID: UUID?) {
        select(nil)
        error = nil
        for provider in [AgentProvider.local, .claude, .codex] { composerSelections[newChatID, provider] = .init() }
        newChatID = UUID()
        if newProjectID == projectID { loadProjectPermissions() }
        else { newProjectID = projectID }
        useWorktree = false
        setVisibleDraft("")
        reloadProfiles()
        let savedChoice = (try? stores.value(forKey: "agent.lastProfile")).flatMap(AgentProviderChoice.init(id:))
        let savedProvider = (try? stores.value(forKey: "agent.lastProvider")).flatMap(AgentProvider.init(rawValue:))
        let restored = savedChoice.flatMap { allChoices.contains($0) ? $0 : nil }
            ?? allChoices.first { $0.provider == savedProvider }
            ?? allChoices.first
        claudeProfile = "default"
        codexProfile = "default"
        applyChoice(restored ?? .init(provider: .local), chatID: nil)
        authProvider = nil
        try? loadSettings()
    }
    #if DEBUG
    // Set only by the isolated self-driver, never persisted as a preference.
    var selfDriveCodexModel: String? {
        didSet { settings = settings.filter { $0.value.provider != .codex }; try? loadSettings() }
    }
    var selfDriveLocalModel: String? {
        didSet { settings = settings.filter { $0.value.provider != .local }; try? loadSettings() }
    }
    var selfDriveClaudeModel: String? {
        didSet { settings = settings.filter { $0.value.provider != .claude }; try? loadSettings() }
    }
    #endif
    private var newSessionModel: String {
        #if DEBUG
        if provider == .codex, let selfDriveCodexModel { return selfDriveCodexModel }
        if provider == .local, let selfDriveLocalModel { return selfDriveLocalModel }
        if provider == .claude, let selfDriveClaudeModel { return selfDriveClaudeModel }
        #endif
        if provider == .copilot { return "auto" }
        return selectedProviderProfile?.defaultModel ?? (provider == .local ? "local" : "default")
    }
    private var selectedProviderProfile: AgentProviderProfile? { providerProfiles.first { $0.choice == choice } }
    private var newSessionEffort: String? { provider.usesSingleProfile ? nil : selectedProviderProfile?.defaultEffort }

    private var settings: [String: AgentChatSession] = [:]
    private let autoContinue: AgentAutoContinueLifecycle?
    private var autoContinueSubscription: Task<Void, Never>?
    private var autoContinueRevision = 0
    private var updatingAutoContinue = Set<UUID>()
    private var approvalSubscription: Task<Void, Never>?
    private var respondingRequests: Set<String> = []
    private var observedModes: [UUID: (input: UUID?, mode: AgentMode)] = [:]
    private(set) var approvalSuggestions: [AgentApprovalSuggestion] = []
    private var subscription: Task<Void, Never>?
    private var loginTask: Task<Void, Never>?
    private var loginToken: UUID?
    private var pendingExpiry: Task<Void, Never>?
    private var sending: [UUID: UUID] = [:]
    private var stopping: Set<UUID> = []
    private var submittedText: Set<UUID> = []
    private var stoppedSends: Set<UUID> = []
    private var attempts: [UUID: (input: AgentInput, provider: AgentProvider, accountID: String?)] = [:]
    private var composerSelections = AgentComposerSelections()
    private var handledFailures: Set<UUID> = []
    private(set) var state: ChatState?
    private var previewTask: Task<Void, Never>?
    private var refreshingHistory = Set<UUID>()
    private var refreshedInputs: [UUID: UUID] = [:]
    private(set) var discoveringNativeSessions = false
    private(set) var nativeDiscoveryError: String?
    var nativeDiscoveryFailed: Bool { nativeDiscoveryError != nil }
    var displayEntries: [AgentTranscriptEntry] { state?.entries ?? [] }
    func refreshNativePreview() async {
        guard let id = chatID, state?.isRunning != true, sending[id] == nil else { return }
        guard refreshingHistory.insert(id).inserted else { return }
        defer { refreshingHistory.remove(id) }
        do {
            try await manager.refreshNativeHistory(chatID: id)
            guard !Task.isCancelled, chatID == id else { return }
        } catch AgentSessionManagerError.chatBusy { return }
        catch {
            guard !Task.isCancelled, chatID == id else { return }
            // Native refresh is supplemental. Keep the canonical transcript
            // and leave normal chatting quiet when the native store lags.
            return
        }
    }
    func discoverNativeSessions() async {
        guard !terminating, !discoveringNativeSessions else { return }
        discoveringNativeSessions = true; nativeDiscoveryError = nil
        defer { discoveringNativeSessions = false }
        for choice in allChoices where choice.provider.supportsNativeHistory && backend(for: choice) != nil {
            do { _ = try await manager.discoverNativeSessions(provider: choice.provider, profile: choice.profile) }
            catch is CancellationError { return }
            catch AgentFailure.notInstalled { continue }
            catch AgentNativeHistoryError.identityConflict {
                nativeDiscoveryError = "Native chat ownership conflicts with project folders or worktrees. Check project folders, then refresh."
            }
            catch { nativeDiscoveryError = "Native history could not be refreshed. Retry." }
        }
    }
    private var terminating = false
    private(set) var error: String?
    private(set) var authProvider: AgentProvider?
    var selectedSignInProvider: AgentProvider? {
        ChatSettings.signInProvider(for: choice, statuses: profileStatuses)
    }
    var composerAuthProvider: AgentProvider? { selectedSignInProvider ?? authProvider }
    private(set) var signingIn: AgentProvider?
    private(set) var statuses: [AgentProvider: AgentStatus] = [:]
    private(set) var catalogs: [AgentProviderChoice: [AgentModel]] = [:]
    private(set) var providerLimits: [AgentProvider: [AgentRateLimitWindow]] = [:]
    private var modelLoads: [AgentProviderChoice: (token: UUID, task: Task<[AgentModel], Error>)] = [:]

    init(manager: AgentSessionManager, stores: Stores, backends: [AgentProvider: any AgentBackend], profileBackends: AgentProfileBackends? = nil, claudeDefaultDirectory: URL? = nil, agentSetup: AgentSetupCoordinator? = nil, forgeEnvironment: [String: String] = ProcessInfo.processInfo.environment, autoContinue: AgentAutoContinueLifecycle? = nil) {
        self.claudeDefaultDirectory = claudeDefaultDirectory ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".claude")
        self.profileBackends = profileBackends
        self.manager = manager; self.stores = stores; self.backends = backends
        self.agentSetup = agentSetup
        self.autoContinue = autoContinue
        signInCoordinator = ProviderSignIn(persistence: stores)
        hasPendingSend = (try? stores.pendingSend()) != nil
        gitActions = AgentGitActionCoordinator(persistence: stores, audit: { _ = try stores.record($0) })
        let registry = ForgeRegistry(environment: forgeEnvironment)
        forgeActions = AgentForgeActionCoordinator(persistence: stores, registry: registry, audit: { _ = try stores.record($0) })
        pullRequestWatcher = PullRequestWatcher(persistence: stores, manager: manager, registry: registry,
            git: GitWorkspace(environment: forgeEnvironment))
        let scopedFactory: AgentSessionManager.ProfileBackendFactory? = profileBackends.map { pool in
            { @Sendable choice in try pool.backend(choice) }
        }
        conversationActions = AgentConversationActions(persistence: stores, git: gitActions,
            worktreeStorage: AitvarasPaths.stateDirectory.appendingPathComponent("AgentWorktrees", isDirectory: true), backend: { provider in
                guard let backend = backends[provider] else { throw AgentFailure.notInstalled }; return backend
            }, profileBackend: scopedFactory, audit: { _ = try stores.record($0) })
        reloadProfiles()
        if let autoContinue {
            autoContinueSubscription = Task { [weak self] in
                for await _ in await autoContinue.updates() {
                    guard !Task.isCancelled, let self else { return }
                    self.autoContinueRevision &+= 1
                }
            }
        }
        approvalSubscription = Task { [weak self, manager] in
            for await suggestions in await manager.approvalUpdates() {
                guard !Task.isCancelled, let self else { return }
                if self.approvalSuggestions != suggestions { self.approvalSuggestions = suggestions }
            }
        }
    }
    var chatID: UUID? { _ = selectionRevision; return selection.chatID }
    var provider: AgentProvider { _ = selectionRevision; return selection.provider }

    private func selectComposer(_ id: UUID?, provider: AgentProvider) {
        let previousDraft = selection.draft
        selection.select(id, provider: provider)
        selectionRevision &+= 1
        if !selection.draft.utf8.elementsEqual(previousDraft.utf8) { draftRevision &+= 1 }
    }

    private(set) var composerInsertionRevision = UUID()
    @discardableResult
    private func setVisibleDraft(_ value: String) -> Bool {
        guard !value.utf8.elementsEqual(selection.draft.utf8) else { return false }
        selection.draft = value
        draftRevision &+= 1
        return true
    }

    func editDraft(_ value: String) {
        if setVisibleDraft(value) { invalidatePending() }
    }

    var draft: String {
        get { _ = draftRevision; return selection.draft }
        set {
            editDraft(newValue)
            composerInsertionRevision = UUID()
        }
    }
    var composerOwnerID: UUID { chatID ?? newChatID }
    var currentProjectID: UUID? { chatID == nil ? newProjectID : selectedProjectID }
    var canAskSideQuestion: Bool {
        guard provider == .claude, !isBusy, let chatID,
              let session = try? stores.agentSession(chatID: chatID, provider: .claude) else { return false }
        return session.sessionID != nil && session.forkOrigin?.pending != true
    }
    func prepareSideQuestion() {
        guard canAskSideQuestion else { error = AgentConversationText.sideQuestionUnavailable; return }
        if AgentConversationText.sideQuestion(in: draft) == nil { draft = "/btw " + draft }
    }
    func askSideQuestion(_ question: String) {
        guard canAskSideQuestion, let owner = chatID else { error = AgentConversationText.sideQuestionUnavailable; return }
        guard !question.isEmpty else { error = "Write a question after /btw."; return }
        dismissSideQuestion()
        let token = UUID(); sideQuestionToken = token
        sideQuestionVisible = true; sideQuestionBusy = true; sideQuestionAnswer = nil
        if AgentConversationText.sideQuestion(in: draft) == question { draft = "" }
        sideQuestionTask = Task {
            defer { if sideQuestionToken == token { sideQuestionBusy = false; sideQuestionTask = nil } }
            do {
                let answer = try await conversationActions.sideQuestion(chatID: owner, question: question)
                guard !Task.isCancelled, sideQuestionToken == token, chatID == owner else { return }
                sideQuestionAnswer = answer
            } catch {
                guard !Task.isCancelled, sideQuestionToken == token, chatID == owner else { return }
                sideQuestionAnswer = "The side question could not be answered. Try again."
                if draft.isEmpty { draft = "/btw " + question }
            }
        }
    }
    func dismissSideQuestion() {
        sideQuestionToken = UUID(); sideQuestionTask?.cancel(); sideQuestionTask = nil
        sideQuestionVisible = false; sideQuestionAnswer = nil; sideQuestionBusy = false
    }
    func replyWithQuote(_ entry: AgentTranscriptEntry, selection: String?) {
        guard chatID == entry.chatID else { return }
        draft = AgentConversationText.appending(AgentConversationText.quote(entry.text, selection: selection), to: draft)
    }
    func addDiffContext(_ context: String, owner: UUID) {
        guard chatID == owner else { return }
        draft = AgentConversationText.appending(context, to: draft)
    }
    @discardableResult func fork(_ entry: AgentTranscriptEntry, editedText: String? = nil, inPlace: Bool = false) async -> Bool {
        guard chatID == entry.chatID, !isBusy, !gitBusy, !conversationBusy else { return false }
        let owner = entry.chatID
        conversationBusy = true
        do {
            let result = try await conversationActions.fork(chatID: owner, messageID: entry.id, editedText: editedText, inPlace: inPlace)
            guard chatID == owner, !terminating, !Task.isCancelled else { conversationBusy = false; activityChanged?(); return false }
            select(result.chatID); didCreateChat?(result.chatID)
            conversationBusy = false
            if let input = result.input {
                draft = input.text
                composerSelection = .init()
                composerSelection.attachments = input.attachments; composerSelection.mentions = input.mentions; composerSelection.command = input.command
                await send()
            }
            return true
        } catch {
            conversationBusy = false
            guard chatID == owner, !terminating, !Task.isCancelled else { return false }
            if case AgentConversationError.worktreeUnavailable(let child) = error {
                select(child); didCreateChat?(child)
                if let editedText { draft = editedText }
                self.error = "The fork's worktree could not be prepared. Its isolation intent has been retained."
                return true
            } else if error as? AgentConversationError == .dirtyWorktree {
                self.error = AgentConversationError.dirtyWorktreeReason; return false
            } else {
                self.error = editedText != nil ? "This message can't be edited right now. Wait until the chat is idle and try again."
                    : "This message could not be forked. Choose a completed Claude assistant message."
                return false
            }
        }
    }
    var commandCatalogContext: AgentCommandCatalogContext {
        .init(ownerID: composerOwnerID, projectID: currentProjectID, directory: projectDirectory, provider: provider, revision: catalogRevision)
    }
    func invalidateCommandCatalog() {
        catalogRevision = UUID()
        agentSetupRevision = UUID()
        composerSelections[composerOwnerID, provider].command = nil
    }
    var composerSelection: AgentComposerSelection {
        get { composerSelections[composerOwnerID, provider] }
        set {
            invalidatePending(); composerSelections[composerOwnerID, provider] = newValue
        }
    }
    var hasInput: Bool { !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !composerSelection.attachments.isEmpty }
    var projectDirectory: URL? {
        if chatID == nil {
            guard let newProjectID, let folder = try? stores.workspaceFolders(projectID: newProjectID).first else { return nil }
            return URL(fileURLWithPath: folder.path, isDirectory: true)
        }
        return settings[settingsKey].map { URL(fileURLWithPath: $0.cwd, isDirectory: true) }
    }

    func attach(_ url: URL, chatID: UUID, provider: AgentProvider) async {
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        let task = Task.detached { try AgentAttachment.read(url) }
        do {
            let file = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
            try addAttachment(file, chatID: chatID, provider: provider)
        } catch { attachmentFailed(error, chatID: chatID, provider: provider) }
    }
    func attachImage(_ data: Data, chatID: UUID, provider: AgentProvider) async {
        let task = Task.detached(priority: .userInitiated) { try AgentAttachment.pastedImage(from: data) }
        do {
            let image = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
            try addAttachment(image, chatID: chatID, provider: provider)
        } catch { attachmentFailed(error, chatID: chatID, provider: provider) }
    }
    func attachmentLoadFailed(chatID: UUID, provider: AgentProvider) {
        attachmentFailed(AgentAttachmentError.missingFile, chatID: chatID, provider: provider)
    }
    private func addAttachment(_ file: AgentAttachment, chatID: UUID, provider: AgentProvider) throws {
        guard provider.supportsAttachments else { throw AgentFailure.unsupported }
        if provider == .codex, file.kind == .pdf { throw AgentAttachmentError.unsupportedType }
        var value = composerSelections[chatID, provider]
        try value.add(file)
        composerSelections[chatID, provider] = value
        if self.composerOwnerID == chatID, self.provider == provider { invalidatePending(); error = nil }
    }
    private func attachmentFailed(_ failure: Error, chatID: UUID, provider: AgentProvider) {
        guard self.composerOwnerID == chatID, self.provider == provider, !(failure is CancellationError) else { return }
        switch failure as? AgentAttachmentError {
        case .tooLarge: error = "Attachments must total 512 KB or less."
        case .tooMany: error = "Attach up to 8 files."
        case .missingFile: error = "That file could not be read. Choose it again."
        default: error = "Use a text file or PNG, JPEG, GIF or WebP image\(provider == .claude ? ", or PDF." : ".")"
        }
    }
    func commands() async throws -> [AgentCommand] {
        guard let directory = projectDirectory, let backend = backend(for: choice) else { throw AgentFailure.unsupported }
        let owner = composerOwnerID, chosenProvider = provider
        let context = commandCatalogContext
        let projectID = try chatID.map { try stores.agentProjectID(chatID: $0) } ?? newProjectID
        let commands: [AgentCommand]
        let setupNotice: String?
        if let claude = backend as? ClaudeBackend {
            do {
                let catalog = try await claude.commandCatalog(directory: directory, projectID: projectID)
                commands = catalog.commands; setupNotice = catalog.setup?.notice
            } catch AgentFailure.unsupported { commands = []; setupNotice = nil }
        } else {
            commands = try await backend.commands(directory: directory, projectID: projectID); setupNotice = nil
        }
        if let notice = setupNotice {
            let currentProject = try chatID.map { try stores.agentProjectID(chatID: $0) } ?? newProjectID
            if composerOwnerID == owner, provider == chosenProvider, projectDirectory == directory,
               currentProject == projectID { error = notice }
        }
        try Task.checkCancellation()
        guard context == commandCatalogContext else { throw CancellationError() }
        return provider == .claude ? AgentCommandCatalog.withConversationCommands(commands) : commands
    }
    func files(query: String) async throws -> [AgentFileMention] {
        guard let directory = projectDirectory, let backend = backend(for: choice) else { throw AgentFailure.unsupported }
        return try await backend.files(query: query, directory: directory)
    }
    private func clearComposer(chatID: UUID, provider: AgentProvider, sent: AgentInput) {
        var value = composerSelections[chatID, provider]
        value.attachments.removeAll { file in sent.attachments.contains { $0.id == file.id } }
        value.mentions.removeAll { sent.mentions.contains($0) }
        if value.command == sent.command { value.command = nil }
        composerSelections[chatID, provider] = value
    }
    var isBusy: Bool { state?.isRunning == true || chatID.map { sending[$0] != nil } == true }
    var canSubmit: Bool {
        guard hasConfiguredProvider, selectedSignInProvider == nil else { return false }
        if provider == .copilot, let status = profileStatuses[choice], status.authentication != .subscription { return false }
        guard let id = chatID else { return !terminating && !creatingChat && newProjectID != nil && signingIn == nil }
        return !terminating && !gitBusy && !stopping.contains(id) && sending[id] == nil && !submittedText.contains(id) && signingIn == nil
            && !queueChanges.contains(id)
    }
    private var settingsKey: String { "\(composerOwnerID.uuidString).\(choice.id)" }
    var localProviderDetail: String {
        if backends[.local] is LocalBackend { return "Install opencode for tools. opencode is not installed; Local uses text-only inference." }
        if statuses[.local]?.authentication == .unavailable { return "Ollama is not running or has no installed local models." }
        return "opencode · sandboxed on this Mac. Web search is off."
    }
    var currentContextUsage: AgentUsage? {
        guard let sessionID = settings[settingsKey]?.id else { return nil }
        return state?.contextUsage(sessionID: sessionID)
    }
    var models: [AgentModel] { catalogs[choice] ?? [] }
    var selectedModel: AgentModel? { models.first { $0.id == model } }
    var modelTitle: String {
        if provider == .copilot { return "Auto" }
        if let selectedModel { return modelTitle(selectedModel) }
        return model == "default" ? "Default" : model == "local" ? localModelTitle : model
    }
    func modelTitle(_ value: AgentModel) -> String {
        // The AgentLoop adapter has one routing entry, not a model named Local.
        if provider == .local, value.id == "local", backends[.local] is LocalBackend { return localModelTitle }
        return value.name.caseInsensitiveCompare(provider.rawValue) == .orderedSame ? value.id : value.name
    }
    var model: String {
        get { settings[settingsKey]?.model ?? newSessionModel }
        set {
            guard let value = models.first(where: { $0.id == newValue }), let session = settings[settingsKey], !isBusy else { return }
            saveSettings(ChatSettings.selecting(model: value, in: session))
        }
    }
    var effort: String {
        get { settings[settingsKey]?.effort ?? (provider == .claude ? "medium" : "") }
        set {
            guard !isBusy, newValue.isEmpty || selectedModel?.efforts.contains(newValue) == true,
                  var session = settings[settingsKey] else { return }
            session.effort = newValue.isEmpty ? nil : newValue; saveSettings(session)
        }
    }
    private var selectedPermissions: AgentChatPermissions?
    private func loadProjectPermissions() {
        selectedPermissions = nil
        if let newProjectID {
            do { selectedPermissions = try stores.agentProjectChatPermissions(projectID: newProjectID) }
            catch { self.error = "Project chat permissions could not be loaded." }
        }
    }

    var permissions: AgentChatPermissions {
        get { selectedPermissions ?? AgentChatPermissions(legacy: mode) }
        set {
            do {
                let projectID: UUID?
                if let chatID { projectID = try stores.agentProjectID(chatID: chatID) }
                else { projectID = newProjectID }
                if let projectID {
                    try stores.saveManualAgentChatPermissions(newValue, chatID: chatID, projectID: projectID)
                }
                if let chatID { Task { await manager.permissionsDidChange(chatID: chatID) } }
                selectedPermissions = newValue
                error = nil
            } catch { self.error = "Chat permissions could not be saved." }
        }
    }
    var activePermissions: AgentChatPermissions? {
        guard state?.isRunning == true else { return nil }
        return state?.activePermissions ?? state?.acknowledgedMode.map(AgentChatPermissions.init(legacy:))
    }
    var permissionsApplyNextTurn: Bool {
        guard state?.isRunning == true, let selectedPermissions else { return false }
        return selectedPermissions != state?.activePermissions
    }

    var mode: AgentMode {
        get { settings[settingsKey]?.mode ?? .ask }
        set {
            guard !isBusy, provider != .local || statuses[provider]?.capabilities.contains(.approvals) == true,
                  var session = settings[settingsKey] else { return }
            session.mode = newValue; saveSettings(session)
        }
    }
    private func saveSettings(_ session: AgentChatSession) {
        do {
            var value = session
            // The manager may have bound a native identity since the last Send.
            value.sessionID = try stores.agentSession(chatID: value.chatID, choice: value.choice)?.sessionID
            value.forkOrigin = try stores.agentSession(chatID: value.chatID, choice: value.choice)?.forkOrigin
            if chatID != nil { try stores.saveAgentSession(value) }
            settings[settingsKey] = value; invalidatePending()
        } catch { self.error = "Chat settings could not be saved." }
    }

    func select(_ id: UUID?) {
        guard id != chatID else { return }
        dismissSideQuestion()
        subscription?.cancel()
        previewTask?.cancel()
        // View changes cancel a browser flow and invalidate its automatic send.
        if loginToken != nil { cancelSignIn() }
        if let pending = try? stores.pendingSend(), pending.session.chatID != id { invalidatePending() }
        resourceScope = ChatResourceScope()
        selectedProjectID = nil
        selectedPermissions = nil
        state = id.flatMap { sidebarStates[$0] }; error = nil; authProvider = nil; changes = nil; canDiscardChanges = false; branchStatus = nil; pushDisabledReason = "Refresh branch status first."; gitError = nil
        pullRequest = nil; pullRequestBinding = id.flatMap { try? stores.agentPullRequest(chatID: $0) }; pullRequestChecks = []; forgeError = nil; forgeDraft = nil; forgeKind = nil; forgeNeedsSignIn = false; forgeRefreshID = nil
        pullRequestCheckedAt = nil; pullRequestSignedIn = false
        do {
            let saved = try stores.value(forKey: id.map { "agent.provider.\($0.uuidString)" } ?? "agent.lastProvider")
            let selectedProvider = saved.flatMap(AgentProvider.init(rawValue:))
            if let id {
                claudeProfile = try stores.selectedProviderProfile(chatID: id, provider: .claude)
                codexProfile = try stores.selectedProviderProfile(chatID: id, provider: .codex)
            }
            let previousSession: AgentProviderChoice?
            if selectedProvider == nil, let id, let turn = try stores.latestAgentTurn(chatID: id) {
                previousSession = try stores.agentSessions(chatID: id).first { $0.id == turn.sessionID }?.choice
            } else { previousSession = nil }
            let restored = selectedProvider.map { effectiveChoice($0) } ?? previousSession ?? allChoices.first ?? .init(provider: .local)
            applyChoice(restored, chatID: id)
            try loadSettings()
            if let id { selectedPermissions = try stores.agentChatPermissions(chatID: id) }
            else { loadProjectPermissions() }
            if let id, state == nil { state = ChatState(chatID: id, entries: try stores.agentEntries(chatID: id)) }
            if let pending = try stores.pendingSend(), pending.session.chatID == id {
                if pending.expiresAt > .now, pending.session.choice == choice {
                    authProvider = provider; error = "Sign in to \(provider.displayName)"
                    armPendingExpiry(pending)
                } else { try clearPendingSend() }
            }
            guard let id else { return }
            subscription = Task { [weak self, manager] in
                do {
                    for await state in try await manager.updates(chatID: id) {
                        guard !Task.isCancelled, let self, self.chatID == id else { return }
                        self.state = state
                        self.observe(state)
                    }
                } catch { if self?.chatID == id { self?.error = "Chat history could not be loaded." } }
            }
        } catch { self.error = "Chat settings could not be loaded." }
    }

    func setProvider(_ value: AgentProvider) {
        let effective = effectiveChoice(value)
        if let selected = allChoices.contains(effective) ? effective : allChoices.first(where: { $0.provider == value }) {
            setChoice(selected)
        }
    }
    func setChoice(_ value: AgentProviderChoice) {
        guard !isBusy, !editingQueuedMessage, !creatingChat, signingIn == nil, value != choice, allChoices.contains(value) else { return }
        do {
            try stores.selectAgentChoice(value, chatID: chatID)
            applyChoice(value, chatID: chatID)
            invalidatePending(); invalidateCommandCatalog(); dismissSideQuestion()
            try loadSettings(); error = nil; authProvider = nil
        } catch { self.error = "Provider selection could not be saved." }
    }

    func refreshResourceScope(projectID: UUID) {
        guard let id = chatID, selectedProjectID == projectID else { return }
        do {
            let folders = try stores.workspaceFolders(projectID: projectID).map { URL(fileURLWithPath: $0.path) }
            let worktree = try stores.agentWorktree(chatID: id)
            let cwd = worktree?.cwdPath ?? folders.first?.path ?? fallbackDirectory(id).path
            resourceScope = ChatResourceScope(directories: [URL(fileURLWithPath: cwd, isDirectory: true)] + folders)
        } catch {
            resourceScope = ChatResourceScope()
        }
    }

    private func loadSettings() throws {
        guard let id = chatID, let chat = try stores.workspaceChat(id: id) else {
            resourceScope = ChatResourceScope()
            if settings[settingsKey] == nil {
                settings[settingsKey] = AgentChatSession(chatID: newChatID, provider: provider, cwd: "/tmp",
                                                       model: newSessionModel, effort: newSessionEffort, providerProfile: choice.profile)
            }
            restoreModelSelection()
            return
        }
        selectedProjectID = chat.projectID
        let folders = try stores.workspaceFolders(projectID: chat.projectID).map { URL(fileURLWithPath: $0.path) }
        let owned = try stores.agentWorktree(chatID: id)
        if try stores.requiresAgentWorktree(chatID: id), owned == nil { throw AgentGitError.creationFailed }
        let cwd = owned?.cwdPath ?? folders.first?.path ?? fallbackDirectory(id).path
        resourceScope = ChatResourceScope(directories: [URL(fileURLWithPath: cwd, isDirectory: true)] + folders)
        // Refresh identities while retaining unsent choices (which are saved immediately).
        settings[settingsKey] = try stores.agentSession(chatID: id, choice: choice)
            ?? AgentChatSession(chatID: id, provider: provider, cwd: cwd,
                                model: newSessionModel, effort: newSessionEffort, providerProfile: choice.profile)
        if settings[settingsKey]?.sessionID == nil { settings[settingsKey]?.cwd = cwd }
        let primary = URL(fileURLWithPath: settings[settingsKey]?.cwd ?? cwd).resolvingSymlinksInPath().standardizedFileURL.path
        settings[settingsKey]?.additionalRootsJSON = try owned?.additionalRootsJSON
            ?? String(decoding: JSONEncoder().encode(folders.filter {
                $0.resolvingSymlinksInPath().standardizedFileURL.path != primary
            }.map(\.path)), as: UTF8.self)
        restoreModelSelection()
    }
    private func restoreModelSelection() {
        guard let session = settings[settingsKey] else { return }
        var automaticallySelect = true
        #if DEBUG
        // A cost-limited run must fail rather than fall back to another model.
        if provider == .codex, selfDriveCodexModel == session.model { automaticallySelect = false }
        if provider == .local, selfDriveLocalModel == session.model { automaticallySelect = false }
        if provider == .claude, selfDriveClaudeModel == session.model { automaticallySelect = false }
        #endif
        let restored = ChatSettings.restoring(session, models: models, automaticallySelect: automaticallySelect)
        if restored != session { saveSettings(restored) }
    }
    private func fallbackDirectory(_ id: UUID) -> URL {
        AitvarasPaths.stateDirectory.appendingPathComponent("AgentChats/\(id.uuidString)", isDirectory: true)
    }

    func refreshChanges(allowWhileBusy: Bool = false) async {
        guard let owner = chatID, let directory = projectDirectory, !gitBusy || allowWhileBusy else { return }
        do {
            let value = try await gitActions.changes(in: directory)
            let branch = try await gitActions.branchStatus(at: value.directory)
            guard chatID == owner, projectDirectory == directory, !gitBusy || allowWhileBusy else { return }
            changes = value; branchStatus = branch
            do {
                let owned = try await gitActions.mapping(chatID: owner)
                guard chatID == owner, projectDirectory == directory, !gitBusy || allowWhileBusy else { return }
                canDiscardChanges = owned?.worktreePath == value.directory.path
                pushDisabledReason = branch.pushRefusal(ownedBranch: owned.map { _ in "aitvaras/chat-\(owner.uuidString.lowercased())" })?.message
            } catch is CancellationError { throw CancellationError() }
            catch {
                guard chatID == owner, projectDirectory == directory, !gitBusy || allowWhileBusy else { return }
                canDiscardChanges = false
                pushDisabledReason = (branch.detached ? AgentGitError.detachedHEAD : (error as? AgentGitError) ?? .ownershipConflict).message
            }
            if gitError == "Changes could not be refreshed." { gitError = nil }
        } catch is CancellationError { return }
        catch {
            guard chatID == owner else { return }
            // Keep the last review visible on a failed refresh; never mistake
            // an unavailable git command for a clean checkout.
            if changes != nil, gitError == nil { gitError = "Changes could not be refreshed." }
            branchStatus = nil; pushDisabledReason = "Refresh branch status first."
            canDiscardChanges = false
        }
    }
    func applyGitChanges(_ expected: ChangesState, owner: UUID, message: String?, pushAfterCommit: Bool = false, expectedBranch: String? = nil) async {
        guard chatID == owner, !isBusy, !gitBusy else { return }
        gitBusy = true
        var committed = false
        do {
            if let message {
                try await gitActions.commit(chatID: owner, expected: expected, message: message, confirmed: true)
                committed = true
                if chatID == owner { await refreshChanges(allowWhileBusy: true) }
                if pushAfterCommit {
                    try await gitActions.push(chatID: owner, confirmed: true, expectedDirectory: expected.directory, expectedBranch: expectedBranch)
                }
            } else {
                try await gitActions.discard(chatID: owner, expected: expected, confirmed: true)
            }
            if chatID == owner { gitError = nil }
        } catch {
            if chatID == owner {
                let reason = (error as? AgentGitError)?.message ?? "Git operation failed. Refresh and try again."
                gitError = committed ? "Committed locally. " + reason : reason
            }
        }
        gitBusy = false
        if chatID == owner { await refreshChanges(); if pushAfterCommit { await refreshPullRequest() } }
    }

    func pushGitBranch(owner: UUID, directory: URL, branch: String) async {
        guard chatID == owner, !isBusy, !gitBusy else { return }
        gitBusy = true
        do {
            try await gitActions.push(chatID: owner, confirmed: true, expectedDirectory: directory, expectedBranch: branch)
            if chatID == owner { gitError = nil }
        } catch {
            if chatID == owner { gitError = (error as? AgentGitError)?.message ?? "Push failed. Refresh and try again." }
        }
        gitBusy = false
        if chatID == owner { await refreshChanges(); await refreshPullRequest() }
    }

    var forgeEnabled: Bool {
        let env = ProcessInfo.processInfo.environment
        return env["AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS"] != "1" && env["AITVARAS_UI_TEST_MODE"] != "1"
    }
    var canCreatePullRequest: Bool {
        guard let branch = branchStatus else { return false }
        return forgeEnabled && pullRequest == nil && !branch.detached && !branch.isDefaultBranch
            && branch.upstream == "origin/" + branch.branch && branch.ahead == 0 && branch.behind == 0
    }
    var canToggleAutoFix: Bool {
        guard forgeEnabled, pullRequestSignedIn, let request = pullRequest, let binding = pullRequestBinding,
              request.state == .open || request.state == .draft else { return false }
        guard binding.number == request.number, binding.repo == request.repo, binding.host == request.host else { return false }
        if binding.watch { return true }
        guard !request.sourceIsFork, let head = request.head, let branchStatus else { return false }
        return !branchStatus.detached && branchStatus.branch == head && branchStatus.upstream == "origin/" + head
    }
    var autoFixStatus: String? {
        guard pullRequestBinding != nil else { return nil }
        if !forgeEnabled { return "Auto-fix is unavailable in this profile." }
        if let state = pullRequest?.state, state == .closed || state == .merged { return "Auto-fix requires an open pull request." }
        if !pullRequestSignedIn { return "Sign in to the forge CLI to use Auto-fix." }
        if !canToggleAutoFix { return "Auto-fix requires the pull request’s branch in this checkout." }
        if pullRequestBinding?.watch != true { return "Auto-fix is off for this pull request." }
        if (try? stores.backgroundWorkPolicy().permits(.pullRequestWatch)) != true { return "Pull request Auto-fix is paused in Activity." }
        return nil
    }
    func setAutoFix(_ on: Bool) async {
        guard canToggleAutoFix, !autoFixBusy, let binding = pullRequestBinding else { return }
        autoFixBusy = true
        defer { autoFixBusy = false }
        do {
            try await pullRequestWatcher.setPullRequestWatch(chatID: binding.chatID, on: on, expected: binding)
            guard chatID == binding.chatID else { return }
            pullRequestBinding = try stores.agentPullRequest(chatID: binding.chatID)
            pullRequestCheckedAt = nil
            forgeError = nil
        } catch {
            if chatID == binding.chatID { forgeError = (error as? ForgeError)?.message ?? "Could not change Auto-fix." }
        }
    }
    func applyPullRequestWatchUpdate(_ update: PullRequestWatchUpdate) {
        guard chatID == update.binding.chatID,
              (try? stores.agentPullRequest(chatID: update.binding.chatID)) == update.binding else { return }
        pullRequestBinding = update.binding
        forgeKind = update.binding.forge
        if let request = update.request {
            pullRequest = request
            pullRequestSignedIn = true
            forgeNeedsSignIn = false
        }
        if let checks = update.checks { pullRequestChecks = checks }
        if update.error == .signedOut || update.error == .notInstalled {
            pullRequestSignedIn = false
            forgeNeedsSignIn = update.error == .signedOut
        }
        pullRequestCheckedAt = update.checkedAt
        forgeError = update.error?.message
    }
    func refreshPullRequest() async {
        guard forgeEnabled, let owner = chatID, let directory = changes?.directory else { return }
        let token = UUID(); forgeRefreshID = token
        do {
            let snapshot = try await forgeActions.refresh(chatID: owner, directory: directory)
            guard chatID == owner, forgeRefreshID == token else { return }
            pullRequest = snapshot.request; pullRequestChecks = snapshot.checks; forgeError = snapshot.checkError?.message; forgeNeedsSignIn = false
            pullRequestSignedIn = snapshot.signedIn
            pullRequestCheckedAt = snapshot.request == nil || snapshot.checkError != nil ? nil : .now
            forgeKind = snapshot.forge
            pullRequestBinding = try? stores.agentPullRequest(chatID: owner)
            if let update = await pullRequestWatcher.status(chatID: owner), let error = update.error, update.binding.watch,
               !(snapshot.signedIn && error == .signedOut),
               chatID == owner, forgeRefreshID == token, pullRequestBinding == update.binding {
                forgeError = error.message
            }
        } catch {
            guard chatID == owner, forgeRefreshID == token else { return }
            let host = branchStatus?.remoteHost
            let kind = try? await forgeActions.kind(host: host)
            guard chatID == owner, forgeRefreshID == token else { return }
            forgeKind = kind; forgeNeedsSignIn = error as? ForgeError == .signedOut
            if forgeNeedsSignIn || error as? ForgeError == .notInstalled { pullRequestSignedIn = false }
            if error as? ForgeError == .notInstalled, let kind {
                forgeError = "Install \(kind.title) CLI (\(kind.executableName)) to see \(kind.requestName)s"
            } else { forgeError = (error as? ForgeError)?.message ?? "Could not refresh pull request." }
        }
    }
    func preparePullRequest() async {
        guard canCreatePullRequest, let owner = chatID, let directory = changes?.directory, !forgeBusy else { return }
        forgeBusy = true; defer { forgeBusy = false }
        do {
            let draft = try await forgeActions.draft(chatID: owner, directory: directory)
            guard chatID == owner else { return }
            forgeKind = draft.kind
            await refreshPullRequest()
            if chatID == owner, pullRequest == nil { forgeDraft = draft }
        } catch {
            guard chatID == owner else { return }
            let kind = try? await forgeActions.kind(host: branchStatus?.remoteHost)
            guard chatID == owner else { return }
            forgeKind = kind
            forgeNeedsSignIn = error as? ForgeError == .signedOut
            if error as? ForgeError == .notInstalled, let kind = forgeKind {
                forgeError = "Install \(kind.title) CLI (\(kind.executableName)) to see \(kind.requestName)s"
            } else { forgeError = (error as? ForgeError)?.message ?? (error as? AgentGitError)?.message ?? "Could not prepare pull request." }
        }
    }
    func dismissForgeDraft() { forgeDraft = nil }
    func createPullRequest(_ draft: ForgeRequestDraft, isDraft: Bool, owner: UUID) async -> Bool {
        guard chatID == owner, !forgeBusy, !gitBusy, !isBusy else { return false }
        forgeBusy = true; defer { forgeBusy = false }
        do {
            let request = try await forgeActions.createPullRequest(chatID: owner, draft: draft, isDraft: isDraft, confirmed: true)
            guard chatID == owner else { return true }
            pullRequest = request; pullRequestBinding = try? stores.agentPullRequest(chatID: owner); forgeDraft = nil; forgeError = nil
            await refreshPullRequest()
            return true
        } catch {
            if chatID == owner { forgeError = (error as? ForgeError)?.message ?? (error as? AgentGitError)?.message ?? "Could not create pull request." }
            return false
        }
    }

    /// No browser or user message is initiated by opening Chat or Settings.
    func refreshStatus(selectedOnly: Bool = false) async {
        reloadProfiles()
        let choices = selectedOnly ? allChoices.filter { $0 == choice } : allChoices
        for entry in choices {
            guard !Task.isCancelled else { return }
            await refreshProfileStatus(entry)
        }
        guard choices.contains(.init(provider: .local)) else { return }
        if backends[.local] is LocalBackend {
            let assigned = MLXEngine.assignedModel(for: .chat)
            localAvailable = MLXEngine.installedModels().contains(assigned)
            if localAvailable { localModelTitle = assigned }
            else {
                let ollama = OllamaEngine()
                localAvailable = await ollama.isAvailable(for: .chat)
                localModelTitle = localAvailable ? await ollama.configuredModelName : "Model unavailable"
            }
        } else {
            localAvailable = (try? await backends[.local]?.models().isEmpty) == false
        }
    }

    func refreshProfileStatus(_ choice: AgentProviderChoice) async {
        let backend = backend(for: choice)
        let status = try? await backend?.status()
        guard !Task.isCancelled, allChoices.contains(choice) else { return }
        if let status {
            applyProfileStatus(status, for: choice)
        } else {
            profileStatuses[choice] = nil
            if choice == effectiveChoice(choice.provider) { statuses[choice.provider] = nil }
        }
    }

    private func applyProfileStatus(_ status: AgentStatus, for choice: AgentProviderChoice) {
        guard allChoices.contains(choice) else { return }
        let previous = profileStatuses[choice]
        let changedAccount = previous != nil && previous?.accountID != status.accountID
        if changedAccount {
            catalogs[choice] = nil
            modelLoads.removeValue(forKey: choice)?.task.cancel()
        }
        if status.authentication != .subscription || changedAccount {
            profileLimits[choice] = nil
            if choice == effectiveChoice(choice.provider) { providerLimits[choice.provider] = nil }
            if choice.provider == .codex {
                codexUsage[choice]?.balance = nil
                codexUsage[choice]?.lastAttempt = nil
                codexUsage[choice]?.message = nil
            }
        }
        profileStatuses[choice] = status
        if choice == effectiveChoice(choice.provider) { statuses[choice.provider] = status }
    }

    func codexResetBalance(for choice: AgentProviderChoice) -> CodexUsageResetBalance? { codexUsage[choice]?.balance }
    func codexResetMessage(for choice: AgentProviderChoice) -> String? { codexUsage[choice]?.message }
    func refreshingCodexUsage(for choice: AgentProviderChoice) -> Bool { codexUsage[choice]?.refreshing == true }
    func redeemingCodexReset(for choice: AgentProviderChoice) -> Bool { codexUsage[choice]?.redeeming == true }

    func refreshCodexUsage(for selected: AgentProviderChoice? = nil, interactive: Bool = false) async {
        let choice = selected ?? self.choice
        guard choice.provider == .codex, allChoices.contains(choice),
              !refreshingCodexUsage(for: choice), !redeemingCodexReset(for: choice),
              let codex = backend(for: choice) as? CodexBackend, !Task.isCancelled else { return }
        let now = ContinuousClock.now
        let interval = interactive ? Duration.seconds(30) : codexUsage[choice]?.retryInterval ?? Self.usageRefreshInterval
        if let previous = codexUsage[choice]?.lastAttempt, previous.duration(to: now) < interval { return }
        codexUsage[choice, default: .init()].lastAttempt = now
        codexUsage[choice, default: .init()].refreshing = true
        defer { codexUsage[choice]?.refreshing = false }
        if profileStatuses[choice] == nil, let status = try? await codex.status() {
            applyProfileStatus(status, for: choice)
        }
        let loaded = await loadCodexUsage(codex, choice: choice)
        if Task.isCancelled && !loaded { codexUsage[choice]?.lastAttempt = nil }
        else { codexUsage[choice]?.retryInterval = loaded ? Self.usageRefreshInterval : .seconds(1800) }
    }

    @discardableResult
    private func loadCodexUsage(_ codex: CodexBackend, choice: AgentProviderChoice) async -> Bool {
        guard let usage = try? await codex.usageSnapshot(), allChoices.contains(choice) else { return false }
        codexUsage[choice, default: .init()].balance = usage.resets
        profileLimits[choice] = usage.windows
        if choice == effectiveChoice(.codex) { providerLimits[.codex] = usage.windows }
        return true
    }

    func redeemCodexReset(_ credit: CodexUsageResetCredit, for choice: AgentProviderChoice) async {
        guard choice.provider == .codex, allChoices.contains(choice),
              !refreshingCodexUsage(for: choice), !redeemingCodexReset(for: choice),
              codexResetBalance(for: choice)?.credits.contains(credit) == true,
              let codex = backend(for: choice) as? CodexBackend else { return }
        codexUsage[choice, default: .init()].redeeming = true
        defer { codexUsage[choice]?.redeeming = false }
        codexUsage[choice]?.message = nil
        do {
            let outcome = try await codex.redeemUsageReset(credit, confirmed: true, audit: { [stores] event in
                _ = try stores.record(event)
            })
            switch outcome {
            case .reset, .alreadyRedeemed: codexUsage[choice]?.message = "Codex reset applied."
            case .nothingToReset: codexUsage[choice]?.message = "None of the covered limits needs a reset yet."
            case .noCredit: codexUsage[choice]?.message = "This reset is no longer available."
            }
        } catch {
            codexUsage[choice]?.message = "Couldn’t verify the reset. Check Codex Usage before trying again."
        }
        await loadCodexUsage(codex, choice: choice)
    }

    func loadModels() async {
        let selected = choice
        guard hasConfiguredProvider else { return }
        _ = await availableModels(for: selected)
        guard !Task.isCancelled, choice == selected, !isBusy, signingIn == nil else { return }
        restoreModelSelection()
    }

    func availableModels(for selected: AgentProviderChoice) async -> [AgentModel] {
        guard allChoices.contains(selected) else { return [] }
        if let cached = catalogs[selected] { return cached }
        guard let backend = backend(for: selected) else { return [] }
        let load: (token: UUID, task: Task<[AgentModel], Error>)
        if let existing = modelLoads[selected] { load = existing }
        else {
            load = (UUID(), Task {
                let status = try await backend.status()
                guard status.authentication == .subscription || status.authentication == .local else { return [] }
                let models = try await backend.models()
                return selected.provider == .claude ? ChatSettings.claudeModels(models) : models
            })
            modelLoads[selected] = load
        }
        guard let models = try? await load.task.value else {
            if modelLoads[selected]?.token == load.token { modelLoads.removeValue(forKey: selected) }
            return []
        }
        if modelLoads[selected]?.token == load.token {
            modelLoads.removeValue(forKey: selected)
            if !models.isEmpty, allChoices.contains(selected) { catalogs[selected] = models }
        }
        return catalogs[selected] ?? []
    }

    /// Compatibility entry point for typed actions outside the main composer.
    /// The draft stays owned by its chat if navigation wins the scheduling race.
    func submitText(_ text: String, chatID id: UUID) -> Bool {
        guard chatID == id, canSubmit,
              let chat = try? stores.workspaceChat(id: id), chat.archivedAt == nil,
              let project = try? stores.workspaceProject(id: chat.projectID), project.isVisible else { return false }
        draft = text
        submittedText.insert(id)
        Task { [weak self] in
            guard let self else { return }
            self.submittedText.remove(id)
            guard self.chatID == id, self.draft == text else { return }
            await self.send()
        }
        return true
    }

    func submitNewText(_ text: String) -> Bool {
        guard chatID == nil, canSubmit else { return false }
        let owner = newChatID
        draft = text
        Task { [weak self] in
            guard let self, self.chatID == nil, self.newChatID == owner, self.draft == text else { return }
            await self.send()
        }
        return true
    }

    var messageQueue: AgentMessageQueue { state?.messageQueue ?? .init() }
    var editingQueuedMessage: Bool { chatID.flatMap { queueEdits[$0] } != nil }
    var willQueueMessage: Bool { !editingQueuedMessage && (isBusy || !messageQueue.messages.isEmpty) }
    var canSendQueuedNow: Bool {
        !editingQueuedMessage && messageQueue.dispatchingID == nil && !terminating
            && (!isBusy || provider == .local || (!permissionsApplyNextTurn && statuses[provider]?.capabilities.contains(.followups) == true))
    }

    func editQueuedMessage(_ message: AgentQueuedMessage) async {
        guard let id = chatID, queueEdits[id] == nil, queueChanges.insert(id).inserted else { return }
        defer { queueChanges.remove(id) }
        let originalChoice = choice
        let originalDraft = draft
        do {
            guard let session = try stores.agentSessions(chatID: id).first(where: { $0.id == message.sessionID }) else {
                throw AgentSessionManagerError.missingSession
            }
            if session.choice != choice { setChoice(session.choice) }
            guard session.choice == choice else { throw AgentFailure.invalidTransition }
            let initial = composerSelection
            let message = try await manager.beginQueuedEdit(chatID: id, messageID: message.id)
            guard chatID == id, choice == session.choice else {
                try await manager.endQueuedEdit(chatID: id, messageID: message.id, replacement: nil)
                return
            }
            do {
                let input = try message.restoredInput()
                queueEdits[id] = .init(id: message.id, originalDraft: originalDraft, originalComposition: initial,
                                      originalChoice: originalChoice, editingProvider: provider)
                var composition = AgentComposerSelection()
                composition.attachments = input.attachments
                composition.mentions = input.mentions
                composition.command = input.command
                composerSelection = composition
                draft = input.text
            } catch {
                try? await manager.endQueuedEdit(chatID: id, messageID: message.id, replacement: nil)
                throw error
            }
        } catch {
            if chatID == id {
                if choice != originalChoice { setChoice(originalChoice) }
                self.error = "Queued message could not be opened for editing."
            }
        }
    }

    func finishQueuedEdit(save: Bool) async {
        guard let id = chatID, let editing = queueEdits[id], queueChanges.insert(id).inserted else { return }
        defer { queueChanges.remove(id) }
        let composition = composerSelection
        let replacement = save ? AgentInput(id: editing.id, text: draft, attachments: composition.attachments,
                                           mentions: composition.mentions, command: composition.command) : nil
        do {
            try await manager.endQueuedEdit(chatID: id, messageID: editing.id, replacement: replacement)
            queueEdits[id] = nil
            composerSelections[id, editing.editingProvider] = editing.originalComposition
            selection.setDraft(editing.originalDraft, chatID: id)
            if chatID == id {
                draftRevision &+= 1
                composerInsertionRevision = UUID()
                if choice != editing.originalChoice { setChoice(editing.originalChoice) }
            }
        } catch {
            if chatID == id { self.error = "Queued message could not be saved." }
        }
    }

    func removeQueuedMessage(_ message: AgentQueuedMessage) async {
        guard let id = chatID else { return }
        do { try await manager.removeQueuedMessage(chatID: id, messageID: message.id) }
        catch { if chatID == id { self.error = "Queued message could not be removed." } }
    }

    func moveQueuedMessage(_ messageID: UUID, to targetID: UUID, chatID id: UUID) async {
        guard id == chatID else { return }
        do { try await manager.moveQueuedMessage(chatID: id, messageID: messageID, to: targetID) }
        catch { if chatID == id { self.error = "Queued messages could not be reordered." } }
    }

    func resumeMessageQueue() async {
        guard let id = chatID else { return }
        do { try await manager.resumeMessageQueue(chatID: id) }
        catch { if chatID == id { self.error = "Queue could not be resumed." } }
    }

    func sendQueuedMessageNow(_ message: AgentQueuedMessage) async {
        guard let id = chatID, canSendQueuedNow else { return }
        do { try await manager.sendQueuedMessageNow(chatID: id, messageID: message.id) }
        catch { if chatID == id { self.error = AgentFailure.sendMessage(for: error, provider: message.provider) } }
    }

    /// Shared Claude items (skills, plugins, settings) that appeared after a
    /// separate account was created get linked into it (#89).
    @discardableResult func syncSharedClaudeLinks() -> [String] {
        (try? stores.syncClaudeProfileLinks(claudeDefaultDirectory: claudeDefaultDirectory)) ?? []
    }

    var editingSentMessage: Bool { chatID.flatMap { messageEdits[$0] } != nil }

    /// Puts a sent message back into the composer. Nothing changes until Send.
    func beginMessageEdit(_ entry: AgentTranscriptEntry) {
        guard chatID == entry.chatID, let id = chatID, !isBusy, !editingQueuedMessage, messageEdits[id] == nil else { return }
        messageEdits[id] = .init(entry: entry, originalDraft: draft)
        draft = entry.displayText
        composerInsertionRevision = UUID()
    }

    func cancelMessageEdit() {
        guard let id = chatID, let edit = messageEdits.removeValue(forKey: id) else { return }
        draft = edit.originalDraft
        composerInsertionRevision = UUID()
    }

    /// Send continues from before the message in this chat; `inPlace: false`
    /// keeps the older behavior and opens the edit as a new chat (D34).
    func finishMessageEdit(inPlace: Bool) async {
        guard let id = chatID, let edit = messageEdits[id], hasInput else { return }
        let text = draft
        messageEdits[id] = nil
        draft = edit.originalDraft
        if !(await fork(edit.entry, editedText: text, inPlace: inPlace)), chatID == id {
            messageEdits[id] = edit
            draft = text
        }
    }

    func send(immediately: Bool = false) async {
        if editingSentMessage {
            await finishMessageEdit(inPlace: true)
            return
        }
        if editingQueuedMessage {
            if hasInput { await finishQueuedEdit(save: true) }
            return
        }
        guard hasInput else { return }
        if let question = AgentConversationText.sideQuestion(in: draft) {
            askSideQuestion(question)
            return
        }
        guard canSubmit else { return }
        if let id = chatID {
            let queued = (try? await manager.shouldQueueMessage(chatID: id)) == true
            guard chatID == id, canSubmit, hasInput else { return }
            let localStopAndSend = immediately && provider == .local && isBusy
            if (queued && !immediately) || localStopAndSend {
                let selected = choice
                let composition = composerSelection
                let input = AgentInput(text: draft, attachments: composition.attachments,
                                       mentions: composition.mentions, command: composition.command)
                let draftVersion = selection.draftVersion(chatID: id)
                queueChanges.insert(id)
                defer { queueChanges.remove(id) }
                do {
                    try await manager.enqueueMessage(chatID: id, choice: selected, input: input)
                    accepted(input, chatID: id, provider: selected.provider, draftVersion: draftVersion)
                    if localStopAndSend { try await manager.sendQueuedMessageNow(chatID: id, messageID: input.id) }
                } catch {
                    if chatID == id { self.error = "Message could not be queued or sent." }
                }
                return
            }
            if immediately, isBusy, !canSendQueuedNow {
                error = "Use Queue while the current turn is running."
                return
            }
        }
        #if DEBUG
        if provider == .codex, let selfDriveCodexModel {
            await loadModels()
            guard models.contains(where: { $0.id == selfDriveCodexModel }) else {
                error = "The self-drive Codex model is unavailable."; return
            }
        }
        if provider == .local, let selfDriveLocalModel {
            await loadModels()
            guard models.contains(where: { $0.id == selfDriveLocalModel }) else {
                error = "The self-drive Local model is unavailable."; return
            }
        }
        if provider == .claude, let selfDriveClaudeModel {
            await loadModels()
            guard models.contains(where: { $0.id == selfDriveClaudeModel }) else {
                error = "The self-drive Claude model is unavailable."; return
            }
        }
        #endif
        if chatID == nil {
            guard canSubmit, hasInput, let projectID = newProjectID else { return }
            creatingChat = true
            defer { creatingChat = false }
            let text = draft, chosenProvider = provider, chosenChoice = choice, chosenSettings = settings[settingsKey]
            let composition = composerSelection, requestedPermissions = selectedPermissions
            var createdChat: WorkspaceChat?
            do {
                guard let created = try stores.createChatOnFirstSend(projectID: projectID, text: text, hasAttachments: !composition.attachments.isEmpty, requiresWorktree: useWorktree) else { return }
                createdChat = created
                if let requestedPermissions { try stores.saveAgentChatPermissions(requestedPermissions, chatID: created.id) }
                try stores.selectAgentChoice(chosenChoice, chatID: created.id)
                if useWorktree {
                    let folders = try stores.workspaceFolders(projectID: projectID).map { URL(fileURLWithPath: $0.path) }
                    _ = try await gitActions.create(chatID: created.id, projectID: projectID, folders: folders,
                        storage: AitvarasPaths.stateDirectory.appendingPathComponent("AgentWorktrees", isDirectory: true))
                }
                select(created.id)
                if var session = settings[settingsKey], let chosenSettings {
                    session.model = chosenSettings.model; session.effort = chosenSettings.effort; session.mode = chosenSettings.mode
                    saveSettings(session)
                }
                setVisibleDraft(text)
                composerSelections[created.id, chosenProvider] = composition
                didCreateChat?(created.id)
            } catch {
                if let created = createdChat {
                    // First Send owns this record even if git preparation failed.
                    // Keep its failed ownership evidence and never use the checkout.
                    select(created.id)
                    setVisibleDraft(text)
                    composerSelections[created.id, chosenProvider] = composition
                    didCreateChat?(created.id)
                }
                self.error = useWorktree ? "Worktree could not be prepared. Use New Chat to retry." : "Chat could not be created. Try again."
                return
            }
        }
        restoreModelSelection()
        guard let id = chatID, canSubmit, var session = settings[settingsKey],
              hasInput else { return }
        if provider == .local, backends[provider] is OpencodeBackend, selectedModel == nil {
            error = "Choose an installed local model."; return
        }
        let text = draft, provider = provider, sentChoice = choice, key = settingsKey
        let followup = state?.isRunning == true
        let composition = composerSelection
        let input = AgentInput(text: text, attachments: composition.attachments, mentions: composition.mentions, command: composition.command)
        let draftVersion = selection.draftVersion(chatID: id)
        invalidatePending(); sending[id] = input.id; error = nil; authProvider = nil
        attempts[input.id] = (input, provider, statuses[provider]?.accountID)
        if handledFailures.count > 128 { handledFailures.removeAll() }
        defer { if sending[id] == input.id { sending.removeValue(forKey: id) }; stoppedSends.remove(input.id) }
        do {
            guard let chat = try stores.workspaceChat(id: id), chat.archivedAt == nil,
                  let project = try stores.workspaceProject(id: chat.projectID), project.isVisible else { throw AgentFailure.invalidRequest }
            if followup {
                try await manager.send(chatID: id, provider: provider, input: input, allowFollowup: immediately, onAccepted: { [weak self] in
                    await self?.accepted(input, chatID: id, provider: provider, draftVersion: draftVersion)
                })
                attempts.removeValue(forKey: input.id)
                return
            }
            // A post-turn preview must finish before settings/context are read.
            // Send stays available and owns this input while it waits.
            do { try await manager.waitForNativeHistory(chatID: id) }
            catch where AgentSessionManager.historyUnavailable(error) { /* Send uses retained history. */ }
            guard !stoppedSends.contains(input.id) else { return }
            // Verification also rejects failed/incomplete creation after restart.
            _ = try await gitActions.mapping(chatID: id)
            let projectContext = try stores.workspaceContextPacket(chatID: id).promptText
            let guidanceEnabled = AitvarasPreferences.current.object(forKey: ChatPresentation.preferenceKey) as? Bool ?? true
            session.instructions = guidanceEnabled
                ? [projectContext, ChatPresentation.instructions].filter { !$0.isEmpty }.joined(separator: "\n\n")
                : projectContext
            session.sessionID = try stores.agentSession(chatID: id, choice: sentChoice)?.sessionID
            session.forkOrigin = try stores.agentSession(chatID: id, choice: sentChoice)?.forkOrigin
            guard !stoppedSends.contains(input.id) else { return }
            if session.cwd == fallbackDirectory(id).path {
                try FileManager.default.createDirectory(atPath: session.cwd, withIntermediateDirectories: true)
            } else {
                var directory: ObjCBool = false
                guard FileManager.default.fileExists(atPath: session.cwd, isDirectory: &directory), directory.boolValue else { throw AgentFailure.invalidRequest }
            }
            try await manager.configure(session)
            settings[key] = session
            guard !stoppedSends.contains(input.id) else { return }
            try stores.selectAgentChoice(sentChoice, chatID: id, rememberRecent: true)
            // Starting the manager first guarantees auth failures have a journal.
            try await manager.send(chatID: id, provider: provider, input: input, allowFollowup: immediately, onAccepted: { [weak self] in
                await self?.accepted(input, chatID: id, provider: provider, draftVersion: draftVersion)
            })
        } catch {
            if !immediately, !stoppedSends.contains(input.id),
               (error as? AgentSessionManagerError) == .chatBusy,
               (try? stores.agentTurn(id: input.id)) == nil,
               (try? await manager.shouldQueueMessage(chatID: id)) == true {
                do {
                    try await manager.enqueueMessage(chatID: id, choice: sentChoice, input: input)
                    accepted(input, chatID: id, provider: provider, draftVersion: draftVersion)
                    attempts.removeValue(forKey: input.id)
                    return
                } catch { /* Report the original send failure below. */ }
            }
            if !stoppedSends.contains(input.id) {
                if (error as? AgentSessionManagerError) == .runningChatLimit {
                    attempts.removeValue(forKey: input.id)
                    if chatID == id {
                        authProvider = nil
                        self.error = AgentFailure.sendMessage(for: error, provider: provider)
                    }
                    return
                }
                let failure = (try? await manager.reportSendFailure(chatID: id, inputID: input.id, error: error))
                    ?? AgentFailureDiagnostics.failure(for: error)
                if chatID == id { failed(inputID: input.id, failure: failure) }
                if chatID == id {
                    self.error = showsComposerFailure(inputID: input.id) ? AgentFailure.sendMessage(for: error, provider: provider) : nil
                }
            }
        }
    }
    private func accepted(_ input: AgentInput, chatID: UUID, provider: AgentProvider, draftVersion: UUID?) {
        // Clear before provider startup, including auth failure. The durable
        // user entry owns the accepted text; a later draft is independent.
        if selection.clearDraft(chatID: chatID, ifVersion: draftVersion), selection.chatID == chatID {
            draftRevision &+= 1
        }
        clearComposer(chatID: chatID, provider: provider, sent: input)
    }
    private func observe(_ state: ChatState) {
        if state.activePermissions == nil, let mode = state.acknowledgedMode, let sessionID = state.entries.last?.sessionID,
           let session = try? stores.agentSessions(chatID: state.chatID).first(where: { $0.id == sessionID }),
           observedModes[state.chatID]?.input != state.inputID || observedModes[state.chatID]?.mode != mode {
            observedModes[state.chatID] = (state.inputID, mode)
            if state.isRunning || session.mode == mode {
                settings["\(state.chatID.uuidString).\(session.choice.id)"]?.mode = mode
            }
        }
        recordProfileUsage(state)
        if case .failed(let failure) = state.outcome, let input = state.inputID { failed(inputID: input, failure: failure) }
        if !state.isRunning, let input = state.inputID, state.outcome == .completed { attempts.removeValue(forKey: input) }
        if !state.isRunning, state.outcome == .completed || state.outcome == .interrupted,
           let input = state.inputID, refreshedInputs[state.chatID] != input {
            refreshedInputs[state.chatID] = input
            previewTask = Task { [weak self] in await self?.refreshNativePreview() }
        }
    }
    private func recordProfileUsage(_ state: ChatState) {
        if !state.rateLimits.isEmpty, observedUsage[state.chatID] != state.rateLimits,
           let sessionID = state.entries.last?.sessionID,
           let session = try? stores.agentSessions(chatID: state.chatID).first(where: { $0.id == sessionID }),
           allChoices.contains(session.choice) {
            observedUsage[state.chatID] = state.rateLimits
            let windows = session.provider == .claude
                ? AgentRateLimitWindow.merging(state.rateLimits, into: profileLimits[session.choice] ?? [])
                : state.rateLimits
            profileLimits[session.choice] = windows
            if choice == session.choice { providerLimits[session.provider] = windows }
        }
    }
    private func failed(inputID: UUID, failure: AgentFailure) {
        guard !handledFailures.contains(inputID), let attempt = attempts.removeValue(forKey: inputID) else { return }
        handledFailures.insert(inputID)
        authProvider = failure == .authRequired ? attempt.provider : nil
        error = showsComposerFailure(inputID: inputID) ? AgentFailure.sendMessage(for: failure, provider: attempt.provider) : nil
        guard failure == .authRequired, let id = chatID, attempt.provider == provider else { return }
        do {
            guard let turn = try stores.agentTurn(id: inputID), turn.chatID == id, turn.delivery == .prepared, turn.resendCount == 0,
                  let session = try stores.agentSession(chatID: id, choice: choice) else { return }
            let pending = try PendingSend(inputID: inputID, text: attempt.input.text, session: session, accountID: attempt.accountID,
                                          hasAttachments: !attempt.input.attachments.isEmpty)
            try stores.savePendingSend(pending)
            hasPendingSend = true
            armPendingExpiry(pending)
        } catch {
            self.error = showsComposerFailure(inputID: inputID) ? "Sign in to \(provider.displayName)" : nil
        }
    }

    private func showsComposerFailure(inputID: UUID) -> Bool {
        do {
            let delivery = try stores.agentTurn(id: inputID)?.delivery
            return delivery == nil || delivery == .prepared
        } catch { return false } // Unreadable delivery evidence cannot prove an undelivered input.
    }

    var recoveryErrors: [UUID: String] = [:]
    private var recoveryTasks = Set<UUID>()
    var currentQuotaStop: AgentTranscriptEntry? {
        guard let state, case .failed(.quota) = state.outcome else { return nil }
        return state.entries.reversed().first { entry in
            guard state.canRecover(entry), let stop = entry.stoppedTurn else { return false }
            return stop.choice == choice && stop.reason.kind == .quota && stop.recoveryInputID == nil
        }
    }

    var composerUsageWindows: [AgentRateLimitWindow] {
        if let windows = profileLimits[choice], !windows.isEmpty { return windows }
        guard let stop = currentQuotaStop?.stoppedTurn else { return [] }
        return [.init(id: stop.quotaContext?.windowID ?? "quota", utilization: nil, resetsAt: stop.reason.resetsAt)]
    }

    func autoContinueRow(_ entry: AgentTranscriptEntry) -> AgentAutoContinueRow? {
        guard autoContinue != nil, let stop = entry.stoppedTurn, stop.reason.kind == .quota else { return nil }
        _ = autoContinueRevision
        let store = AgentAutoContinueStore(db: stores.db)
        let intent = try? store.continuation(failedInputID: stop.inputID)
        return AgentAutoContinueRow(stop: stop, intent: intent,
            isCurrent: state?.canRecover(entry) == true)
    }

    func setAutoContinue(_ entry: AgentTranscriptEntry, option: AgentAutoContinueRowOption) {
        guard let autoContinue, let stop = entry.stoppedTurn, chatID == entry.chatID,
              updatingAutoContinue.insert(entry.id).inserted else { return }
        recoveryErrors[entry.id] = nil
        Task {
            defer {
                updatingAutoContinue.remove(entry.id)
                autoContinueRevision &+= 1
            }
            do { try await autoContinue.setRowOption(failedInputID: stop.inputID, option) }
            catch { recoveryErrors[entry.id] = "The automatic continuation choice could not be updated." }
        }
    }

    func isUpdatingAutoContinue(_ entry: AgentTranscriptEntry) -> Bool { updatingAutoContinue.contains(entry.id) }

    func recover(_ entry: AgentTranscriptEntry, action: AgentRecoveryAction) {
        guard let stop = entry.stoppedTurn, chatID == entry.chatID, stop.actions.contains(action),
              !isBusy, !conversationBusy, signingIn == nil, recoveryTasks.insert(entry.id).inserted else { return }
        recoveryErrors[entry.id] = nil
        error = nil; authProvider = nil
        if action == .signIn {
            defer { recoveryTasks.remove(entry.id) }
            setChoice(stop.choice)
            guard choice == stop.choice else {
                recoveryErrors[entry.id] = "The original provider profile is unavailable."
                return
            }
            do {
                guard let fresh = try stores.agentEntries(chatID: entry.chatID).first(where: { $0.id == entry.id })?.stoppedTurn,
                      fresh.actions.contains(.signIn), try stores.latestAgentTurn(chatID: entry.chatID)?.id == stop.inputID,
                      try stores.agentTurn(id: stop.inputID)?.resendCount == stop.attempt else { throw AgentFailure.invalidTransition }
                if let turn = try stores.agentTurn(id: stop.inputID), turn.delivery == .prepared, turn.resendCount == 0,
                   let original = try stores.agentEntries(chatID: entry.chatID).first(where: { $0.id == turn.id }) {
                    let input = try AgentInput.restoring(id: turn.id, text: original.text, payload: original.payloadJSON)
                    attempts[turn.id] = (input, stop.choice.provider, profileStatuses[stop.choice]?.accountID)
                    handledFailures.remove(turn.id)
                    failed(inputID: turn.id, failure: .authRequired)
                }
                signIn(stop.choice)
            } catch { recoveryErrors[entry.id] = AgentFailure.sendMessage(for: error, provider: entry.provider) }
            return
        }
        Task { [weak self] in
            guard let self else { return }
            defer { self.recoveryTasks.remove(entry.id) }
            do {
                try await self.manager.recover(chatID: entry.chatID, stoppedEntryID: entry.id, action: action)
            } catch {
                AgentFailureDiagnostics.logPrivate(error)
                if self.chatID == entry.chatID {
                    self.recoveryErrors[entry.id] = AgentFailure.sendMessage(for: error, provider: entry.provider)
                }
            }
        }
    }
    private func armPendingExpiry(_ pending: PendingSend) {
        pendingExpiry?.cancel()
        pendingExpiry = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(max(0, pending.expiresAt.timeIntervalSinceNow))) }
            catch { return }
            guard let self, let current = try? self.stores.pendingSend(), current.inputID == pending.inputID else { return }
            self.cancelSignIn()
            if self.chatID == pending.session.chatID {
                self.error = "Sign-in timed out. The message remains in this chat."
                self.authProvider = pending.session.provider
            }
        }
    }
    private func clearPendingSend() throws {
        guard hasPendingSend else { return }
        try stores.savePendingSend(nil)
        hasPendingSend = false
    }

    private func invalidatePending() {
        guard hasPendingSend || loginToken != nil else { return }
        if loginToken != nil { cancelSignIn(); return }
        pendingExpiry?.cancel(); pendingExpiry = nil
        do { try clearPendingSend() }
        catch { self.error = "The waiting message could not be cleared." }
    }
    func signIn(_ provider: AgentProvider) {
        signIn(effectiveChoice(provider))
    }
    func signIn(_ selected: AgentProviderChoice) {
        let provider = selected.provider
        guard provider != .local, allChoices.contains(selected), signingIn == nil, let backend = backend(for: selected) else { return }
        signingInChoice = selected; profileError = nil
        let token = UUID(), selectedChat = chatID
        loginToken = token; signingIn = provider
        loginTask = Task { [weak self] in
            guard let self else { return }
            defer { if self.loginToken == token { self.loginToken = nil; self.signingIn = nil; self.signingInChoice = nil } }
            var retriedInput: UUID?
            do {
                try self.stores.authorizeProviderSignIn(selected)
                try await self.signInCoordinator.signIn(backend: backend) { [weak self] url in
                    await self?.openSignInURL(url, token: token)
                }
                try Task.checkCancellation()
                guard self.loginToken == token else { return }
                let status = try await backend.status()
                try Task.checkCancellation()
                guard self.loginToken == token else { return }
                self.applyProfileStatus(status, for: selected)
                guard status.authentication == .subscription else { throw AgentFailure.authRequired }
                if provider == .codex { Task { await self.refreshCodexUsage(for: selected, interactive: true) } }
                self.catalogs[selected] = nil
                self.modelLoads.removeValue(forKey: selected)?.task.cancel()
                if let pending = try self.stores.pendingSend(), pending.session.choice == selected, self.choice == selected,
                   self.chatID == selectedChat, self.chatID == pending.session.chatID, self.provider == provider,
                   let turn = try self.stores.agentTurn(id: pending.inputID),
                   let session = try self.stores.agentSession(chatID: pending.session.chatID, choice: selected),
                   let chat = try self.stores.workspaceChat(id: pending.session.chatID), chat.archivedAt == nil,
                   try self.stores.workspaceProject(id: chat.projectID)?.isVisible == true {
                    _ = try await self.signInCoordinator.consume(inputID: pending.inputID, turn: turn, session: session, accountID: self.statuses[provider]?.accountID)
                    self.hasPendingSend = (try? self.stores.pendingSend()) != nil
                    try Task.checkCancellation()
                    guard self.loginToken == token, self.chatID == selectedChat, self.provider == provider else { return }
                    self.pendingExpiry?.cancel(); self.pendingExpiry = nil
                    self.handledFailures.remove(pending.inputID)
                    guard let entry = try self.stores.agentEntries(chatID: pending.session.chatID).first(where: { $0.id == pending.inputID }) else {
                        throw ProviderSignInError.staleIntent
                    }
                    let retryInput = try AgentInput.restoring(id: pending.inputID, text: pending.text, payload: entry.payloadJSON)
                    self.attempts[pending.inputID] = (retryInput, provider, self.statuses[provider]?.accountID)
                    retriedInput = pending.inputID
                    self.error = nil; self.authProvider = nil; self.signingIn = nil; self.signingInChoice = nil
                    // Login has finished. View changes and draft edits must no
                    // longer cancel the manager's now-owned delivery task.
                    self.loginToken = nil; self.loginTask = nil
                    self.sending[pending.session.chatID] = pending.inputID
                    defer {
                        if self.sending[pending.session.chatID] == pending.inputID {
                            self.sending.removeValue(forKey: pending.session.chatID)
                        }
                    }
                    // Retry shares the original ID; manager atomically claims it once.
                    try await self.manager.resendPrepared(turnID: pending.inputID)
                    if self.handledFailures.contains(pending.inputID) { return }
                } else { try self.clearPendingSend() }
                guard self.chatID == selectedChat else { return }
                self.error = nil; self.authProvider = nil
            } catch {
                if retriedInput != nil {
                    guard self.chatID == selectedChat, self.provider == provider else { return }
                } else {
                    guard self.loginToken == token else { return }
                }
                try? self.clearPendingSend()
                if (error as? ProviderSignInError) == .staleIntent {
                    self.error = nil; self.authProvider = nil
                } else if let retriedInput {
                    guard let currentChat = self.chatID else { return }
                    let failure = (try? await self.manager.reportSendFailure(chatID: currentChat, inputID: retriedInput, error: error))
                        ?? AgentFailureDiagnostics.failure(for: error)
                    guard self.chatID == currentChat, self.choice == selected else { return }
                    self.failed(inputID: retriedInput, failure: failure)
                } else {
                    self.error = error is CancellationError ? nil : "Sign-in did not complete. The message remains in this chat."
                    self.authProvider = self.choice == selected ? provider : nil
                    self.profileError = error is CancellationError ? nil : "Sign-in did not complete for \(self.title(selected)). Try again."
                }
            }
        }
    }
    private func openSignInURL(_ url: URL, token: UUID) {
        guard loginToken == token else { return }
        NSWorkspace.shared.open(url)
    }
    func cancelSignIn() {
        pendingExpiry?.cancel(); pendingExpiry = nil
        loginToken = nil; loginTask?.cancel(); loginTask = nil; signingIn = nil; signingInChoice = nil
        do { try clearPendingSend(); error = nil; authProvider = nil }
        catch { self.error = "The waiting message could not be cleared." }
    }
    func stop() async {
        guard let id = chatID, stopping.insert(id).inserted else { return }
        defer { stopping.remove(id) }
        let pending = sending[id]
        if let pending { stoppedSends.insert(pending) }
        do { try await manager.stop(chatID: id) }
        catch { self.error = "The response could not be stopped." }
        if sending[id] == pending { sending.removeValue(forKey: id) }
    }
    func shutdown() async throws {
        terminating = true
        dismissSideQuestion()
        await conversationActions.shutdown()
        await agentSetup?.shutdown()
        previewTask?.cancel()
        cancelSignIn(); stoppedSends.formUnion(sending.values)
        modelLoads.values.forEach { $0.task.cancel() }; modelLoads.removeAll()
        // Local cleanup must run even when journaling fails, and before a
        // different backend's shutdown can throw. Await the process-group kill.
        do { try await manager.shutdown() }
        catch {
            for case let opencode as OpencodeBackend in backends.values { await opencode.shutdown() }
            throw error
        }
        sidebarTasks.values.forEach { $0.cancel() }; sidebarTasks.removeAll()
        for case let opencode as OpencodeBackend in backends.values { await opencode.shutdown() }
        let configuredBackends = profileBackends?.snapshot() ?? []
        var seen = Set<ObjectIdentifier>()
        for case let codex as CodexBackend in configuredBackends + Array(backends.values) {
            if seen.insert(ObjectIdentifier(codex)).inserted { try await codex.shutdown() }
        }
    }
    func resumeAfterCancelledTermination() { terminating = false }
    func approvalContext(_ suggestion: AgentApprovalSuggestion) -> String {
        let title = (try? stores.workspaceChat(id: suggestion.chatID))?.title ?? "Chat"
        return "\(title) · \(suggestion.request.scope.session?.provider.displayName ?? "Agent")"
    }
    func respond(chatID: UUID, to request: AgentRequest, with response: AgentResponse) async -> Bool {
        guard respondingRequests.insert(request.identity).inserted else { return false }
        defer { respondingRequests.remove(request.identity) }
        do { try await manager.respond(chatID: chatID, to: request, with: response); return true }
        catch { return false }
    }
    func canAlwaysAllow(chatID: UUID, request: AgentRequest) -> Bool {
        guard AgentToolPolicy.canAlwaysAllow(request), case .permission(let tool) = request.kind,
              let provider = request.scope.session?.provider else { return false }
        let activePolicy = (self.chatID == chatID ? state : sidebarStates[chatID])?.activePermissions
        if let activePolicy {
            guard activePolicy.mcp == .auto, AgentToolPolicy.criticalApprovalReason(tool) == nil else { return false }
        }
        guard tool.name.hasPrefix("mcp__") else { return true }
        guard provider != .codex, let owner = try? stores.workspaceChat(id: chatID),
              let session = try? stores.agentSession(chatID: chatID, provider: provider),
              let context = try? stores.agentMCPLaunchContext(directory: URL(fileURLWithPath: session.cwd), projectID: owner.projectID),
              let resolution = try? AgentMCPResolver.prepare(directory: URL(fileURLWithPath: session.cwd), setup: context.setup, globalServers: context.globalServers) else { return false }
        var fingerprints = (try? resolution.effectiveServers.mapValues { try $0.fingerprint() }) ?? [:]
        for (name, fingerprint) in resolution.repositoryFingerprints where resolution.effectiveServers[name] != nil { fingerprints[name] = fingerprint }
        return AgentToolPolicy.fingerprint(tool: tool.name, servers: fingerprints) != nil
    }
    func alwaysAllow(chatID: UUID, request: AgentRequest) async -> Bool {
        guard respondingRequests.insert(request.identity).inserted else { return false }
        defer { respondingRequests.remove(request.identity) }
        do { try await manager.alwaysAllow(chatID: chatID, request: request); return true }
        catch { return false }
    }
}
