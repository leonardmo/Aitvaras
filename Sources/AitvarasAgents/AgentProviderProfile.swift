import Foundation

/// A configured CLI account or a local model provider.
public struct AgentProviderProfile: Codable, Sendable, Equatable, Identifiable {
    public static let defaultClaudeID = UUID(uuidString: "00000000-0000-0000-0000-000000000001")!
    public static let defaultCodexID = UUID(uuidString: "00000000-0000-0000-0000-000000000002")!
    public static let localID = UUID(uuidString: "00000000-0000-0000-0000-000000000003")!
    public static let copilotID = UUID(uuidString: "00000000-0000-0000-0000-000000000004")!

    public static func defaultID(for provider: AgentProvider) -> UUID {
        switch provider {
        case .claude: defaultClaudeID
        case .codex: defaultCodexID
        case .copilot: copilotID
        case .local: localID
        }
    }
    public var id: UUID
    public var name: String
    public var kind: AgentProvider
    public var badge: String
    public var colour: String
    public var defaultModel: String
    public var defaultEffort: String
    public var configDirectory: String?
    public var sortOrder: Int
    public var createdAt: Date
    public var isDeleted: Bool
    public var nativeProfile: String { id == Self.defaultID(for: kind) ? "default" : id.uuidString }
    public var choice: AgentProviderChoice { .init(provider: kind, profile: nativeProfile) }
    public init(id: UUID = UUID(), name: String, kind: AgentProvider = .claude,
                badge: String = "C", colour: String = "orange",
                configDirectory: String? = nil, sortOrder: Int = 0, createdAt: Date = .now) {
        self.id = id; self.name = name; self.kind = kind; self.badge = badge; self.colour = colour
        defaultModel = switch kind {
        case .claude: "opus"
        case .codex: "default"
        case .copilot: "auto"
        case .local: "local"
        }
        defaultEffort = "medium"; self.configDirectory = configDirectory
        self.sortOrder = sortOrder; self.createdAt = createdAt; isDeleted = false
    }
}

public struct AgentProviderChoice: Hashable, Sendable, Identifiable {
    public let provider: AgentProvider
    public let profile: String
    public var id: String { profile == "default" ? provider.rawValue : provider.rawValue + ":" + profile }
    public init(provider: AgentProvider, profile: String = "default") {
        self.provider = provider; self.profile = provider.usesSingleProfile ? "default" : profile
    }
    public init?(id: String) {
        let parts = id.split(separator: ":", maxSplits: 1).map(String.init)
        guard let first = parts.first, let provider = AgentProvider(rawValue: first),
              parts.count == 1 || !provider.usesSingleProfile && UUID(uuidString: parts[1]) != nil else { return nil }
        self.init(provider: provider, profile: parts.count == 2 ? parts[1] : "default")
    }
    public static func inlineChoices(all: [Self], recent: [Self], selected: Self) -> [Self] {
        var seen = Set<Self>()
        return Array(([selected] + recent + all).filter { all.contains($0) && seen.insert($0).inserted }.prefix(3))
    }
}

/// A single backend owns every launch surface for one CLI home. The factory is
/// synchronous so manager startup and native history use exactly the same scope.
public final class AgentProfileBackends: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [AgentProviderChoice: any AgentBackend] = [:]
    private let factory: @Sendable (AgentProviderChoice) throws -> any AgentBackend
    public init(factory: @escaping @Sendable (AgentProviderChoice) throws -> any AgentBackend) { self.factory = factory }
    public func discard(_ choice: AgentProviderChoice) -> (any AgentBackend)? {
        lock.lock(); defer { lock.unlock() }
        return values.removeValue(forKey: choice)
    }

    public func snapshot() -> [any AgentBackend] {
        lock.lock(); defer { lock.unlock() }
        return Array(values.values)
    }

    public func backend(_ choice: AgentProviderChoice) throws -> any AgentBackend {
        lock.lock(); defer { lock.unlock() }
        if let value = values[choice] { return value }
        let value = try factory(choice); values[choice] = value; return value
    }
}
