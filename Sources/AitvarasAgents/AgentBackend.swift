import Foundation

public enum AgentProvider: String, Codable, CaseIterable, Sendable {
    case claude, codex, copilot, local

    public var displayName: String { self == .copilot ? "GitHub Copilot" : rawValue.capitalized }
    public var usesSingleProfile: Bool { self == .copilot || self == .local }
    public var supportsAttachments: Bool { self == .claude || self == .codex }
    public var supportsNativeHistory: Bool { self == .claude || self == .codex }
}
public enum AgentMode: String, Codable, Sendable { case ask, acceptEdits, plan, auto }
public enum AgentCapability: String, Codable, Sendable {
    case thinking, tools, approvals, plans, questions, followups, history
}

/// Native IDs are meaningful only within their provider, host and profile.
public struct AgentSessionID: Hashable, Codable, Sendable {
    public let provider: AgentProvider
    public let host: String
    public let profile: String
    public let nativeID: String

    public init(provider: AgentProvider, host: String = "local", profile: String, nativeID: String) {
        self.provider = provider; self.host = host; self.profile = profile; self.nativeID = nativeID
    }
}

public struct AgentStatus: Sendable, Equatable {
    /// Unsupported includes API-key and third-party endpoint configurations.
    public enum Authentication: Sendable { case subscription, local, signedOut, unsupported, unavailable }
    public let installed: Bool
    public let authentication: Authentication
    public let capabilities: Set<AgentCapability>
    /// Non-secret opaque account identity, when the native CLI exposes it.
    public let accountID: String?

    public init(installed: Bool, authentication: Authentication, capabilities: Set<AgentCapability>, accountID: String? = nil) {
        self.installed = installed; self.authentication = authentication; self.capabilities = capabilities
        self.accountID = accountID
    }

    public func require(_ capability: AgentCapability) throws {
        guard capabilities.contains(capability) else { throw AgentFailure.unsupported }
    }
}

public struct AgentModel: Sendable, Equatable {
    public let id: String
    public let name: String
    public let efforts: [String]
    public init(id: String, name: String, efforts: [String] = []) {
        self.id = id; self.name = name; self.efforts = efforts
    }
}

public struct AgentSessionConfiguration: Sendable {
    public let directory: URL
    public let resume: AgentSessionID?
    public let additionalDirectories: [URL]
    public let model: String
    public let effort: String?
    private let initialMode: AgentMode
    public var permissions: AgentChatPermissions?
    public var mode: AgentMode { permissions?.mode ?? initialMode }
    public let instructions: String
    /// Ephemeral launch options; AgentChatSession never persists these.
    public var projectID: UUID?
    var gatewayChatID: UUID?
    public var settingsJSON: String?
    public var mcpConfigPath: URL?
    public var includeHookEvents: Bool
    public var strictMCPConfig: Bool
    /// Lean session (#87, opt-in per project): only project and local settings
    /// and only the Aitvaras MCP set, so the personal setup doesn't load.
    public var leanSession = false
    public var knownMessageIDs: Set<String> = []
    public var forkSession = false
    public var resumeSessionAt: String?
    /// Explicit Continue verifies the authoritative resumed-session init only.
    public var verifiesResumeIdentity = false

    public init(directory: URL, resume: AgentSessionID? = nil, model: String,
                effort: String? = nil, mode: AgentMode = .ask, instructions: String = "", additionalDirectories: [URL] = [],
                projectID: UUID? = nil, settingsJSON: String? = nil, mcpConfigPath: URL? = nil,
                includeHookEvents: Bool = true, strictMCPConfig: Bool = false,
                forkSession: Bool = false, resumeSessionAt: String? = nil, permissions: AgentChatPermissions? = nil) {
        self.directory = directory; self.resume = resume; self.model = model
        self.effort = effort; self.initialMode = mode; self.permissions = permissions; self.instructions = instructions; self.additionalDirectories = additionalDirectories
        self.projectID = projectID; self.settingsJSON = settingsJSON; self.mcpConfigPath = mcpConfigPath
        self.includeHookEvents = includeHookEvents; self.strictMCPConfig = strictMCPConfig
        self.forkSession = forkSession; self.resumeSessionAt = resumeSessionAt
    }
    func forking(at message: String?) -> Self {
        var value = self; value.forkSession = message != nil; value.resumeSessionAt = message; return value
    }
}

public struct AgentInput: Sendable, Equatable {
    /// Local durable message identity, retained across a provably safe retry.
    public let id: UUID
    public let text: String
    public let attachments: [AgentAttachment]
    public let mentions: [AgentFileMention]
    public let command: AgentCommand?
    public let automaticIntentID: UUID?
    public init(id: UUID = UUID(), text: String, attachments: [AgentAttachment] = [],
                mentions: [AgentFileMention] = [], command: AgentCommand? = nil, automaticIntentID: UUID? = nil) {
        self.id = id; self.text = text; self.attachments = attachments
        self.mentions = mentions; self.command = command; self.automaticIntentID = automaticIntentID
    }

    /// A CLI only runs a slash command when the input *starts* with it, so a
    /// command must never get a handover prefix (#86). Paths like `/tmp/x`
    /// and `//` aren't commands.
    public var isSlashCommand: Bool {
        if command != nil { return true }
        let trimmed = text.drop { $0.isWhitespace }
        guard trimmed.first == "/" else { return false }
        let name = trimmed.dropFirst().prefix { !$0.isWhitespace }
        return !name.isEmpty && name.allSatisfy { $0.isLetter || $0.isNumber || ":-_".contains($0) }
    }
}

public struct AgentSessionSummary: Sendable, Equatable {
    public let id: AgentSessionID
    public let title: String
    public let directory: URL
    public let sourceVersion: String?
    public let archived: Bool?
    public init(id: AgentSessionID, title: String, directory: URL, sourceVersion: String? = nil, archived: Bool? = nil) {
        self.id = id; self.title = title; self.directory = directory
        self.sourceVersion = sourceVersion; self.archived = archived
    }
}

public struct AgentPage<Element: Sendable>: Sendable {
    public let items: [Element]
    /// nil means complete; an unsuccessful read must throw, not claim completeness.
    public let nextCursor: String?
    /// Native history only: text from unfinished/unknown turns stays visible,
    /// but cannot be passed on as completed context.
    public let completedItemIDs: Set<String>
    public init(items: [Element], nextCursor: String? = nil, completedItemIDs: Set<String> = []) {
        self.items = items; self.nextCursor = nextCursor; self.completedItemIDs = completedItemIDs
    }
}

public protocol AgentBackend: Actor {
    /// The official CLI may open and own its browser sign-in directly.
    nonisolated var opensSignInBrowser: Bool { get }
    /// Local authentication hint only; no prompt, browser or token refresh.
    func status() async throws -> AgentStatus
    /// Browser URLs are transient, never transcript or Activity content.
    func signIn(onBrowserURL: @escaping @Sendable (URL) async -> Void) async throws
    func rateLimits() async throws -> [AgentRateLimitWindow]
    func rateLimitUpdates() async throws -> AsyncStream<[AgentRateLimitWindow]>
    func models() async throws -> [AgentModel]
    func commands(directory: URL) async throws -> [AgentCommand]
    func commands(directory: URL, projectID: UUID?) async throws -> [AgentCommand]
    func setup(directory: URL, projectID: UUID?) async throws -> AgentSetupSnapshot
    func signInMCP(name: String, directory: URL, timeout: Duration,
                   onBrowserURL: @escaping @Sendable (URL) async -> Void) async throws
    func files(query: String, directory: URL) async throws -> [AgentFileMention]
    func sideQuestion(configuration: AgentSessionConfiguration, question: String, timeout: Duration) async throws -> String
    /// Starts or resumes a session without sending a user message.
    func start(_ configuration: AgentSessionConfiguration) async throws -> any AgentRun
    func listSessions(folder: URL, cursor: String?) async throws -> AgentPage<AgentSessionSummary>
    /// nil folder lists the native store; Claude has no archive flag.
    func nativeSessions(folder: URL?, cursor: String?, archived: Bool) async throws -> AgentPage<AgentSessionSummary>
    func readHistory(session: AgentSessionID, cursor: String?) async throws -> AgentPage<AgentEvent>
    /// A cheap identity of the native history (size, modification time), or nil
    /// when the provider can't tell. Equal values mean an unchanged history, so
    /// Send can skip re-reading it (#88).
    func historyFingerprint(session: AgentSessionID) async throws -> String?
    /// The definition of a provider-only MCP server, for "Use for all providers" (#89).
    func providerServerDefinition(name: String, directory: URL?) async throws -> AgentProviderMCPDefinition?
}

extension AgentBackend {
    public func historyFingerprint(session: AgentSessionID) async throws -> String? { nil }
    public func providerServerDefinition(name: String, directory: URL?) async throws -> AgentProviderMCPDefinition? { nil }
    public nonisolated var opensSignInBrowser: Bool { false }
    public func rateLimits() async throws -> [AgentRateLimitWindow] { throw AgentFailure.unsupported }
    public func rateLimitUpdates() async throws -> AsyncStream<[AgentRateLimitWindow]> { throw AgentFailure.unsupported }
    public func nativeSessions(folder: URL?, cursor: String?, archived: Bool) async throws -> AgentPage<AgentSessionSummary> {
        guard let folder, !archived else { throw AgentFailure.unsupported }
        return try await listSessions(folder: folder, cursor: cursor)
    }
    public func commands(directory: URL) async throws -> [AgentCommand] { throw AgentFailure.unsupported }
    public func commands(directory: URL, projectID: UUID?) async throws -> [AgentCommand] { try await commands(directory: directory) }
    public func setup(directory: URL, projectID: UUID?) async throws -> AgentSetupSnapshot { throw AgentFailure.unsupported }
    public func signInMCP(name: String, directory: URL, timeout: Duration = .seconds(300),
                          onBrowserURL: @escaping @Sendable (URL) async -> Void) async throws { throw AgentFailure.unsupported }
    public func files(query: String, directory: URL) async throws -> [AgentFileMention] { throw AgentFailure.unsupported }
    public func sideQuestion(configuration: AgentSessionConfiguration, question: String, timeout: Duration) async throws -> String { throw AgentFailure.unsupported }
}

public protocol AgentRun: Actor {
    /// One live connection generation. Reconnection must allocate a new ID.
    nonisolated var id: UUID { get }
    nonisolated var accountID: String? { get }
    nonisolated var mcpSetup: AgentMCPLaunchStatus? { get }
    nonisolated var permissionSource: AgentPermissionSource { get }
    /// Subscribe before send. Losing events must fail the run, never drop silently.
    nonisolated var events: AsyncThrowingStream<AgentEvent, Error> { get }
    /// Await this durable journal barrier before the first write of this input.
    /// A successful pipe write is still deliveryUnknown, not provider acknowledgement.
    func send(_ input: AgentInput, willDeliver: @escaping @Sendable () async throws -> Void) async throws
    /// Claude queues on stdin; Codex steers the current native turn. The input
    /// has its own durable delivery barrier without replacing the active scope.
    func followup(_ input: AgentInput, willDeliver: @escaping @Sendable () async throws -> Void) async throws
    /// Immediate transport disposal when a native interrupt does not finish.
    func abort() async
    /// Implementations reject wrong generations, resolved IDs and expired requests.
    func respond(to request: AgentRequest, with response: AgentResponse) async throws
    func setMode(_ mode: AgentMode) async throws
    func interrupt() async throws
    /// True once the transport is gone and no later send can succeed. A run
    /// that ends its turn because of that must report it before `turnEnded`.
    var isClosed: Bool { get async }
    /// Releases this run's process and outstanding requests, independent of views.
    func shutdown() async throws
}

extension AgentRun {
    public nonisolated var accountID: String? { nil }
    public nonisolated var mcpSetup: AgentMCPLaunchStatus? { nil }
    public nonisolated var permissionSource: AgentPermissionSource { .repo }
    public var isClosed: Bool { get async { false } }
    public func followup(_ input: AgentInput, willDeliver: @escaping @Sendable () async throws -> Void) async throws {
        throw AgentFailure.unsupported
    }
    public func abort() async { try? await shutdown() }
}
