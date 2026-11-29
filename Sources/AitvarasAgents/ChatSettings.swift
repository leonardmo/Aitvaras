import Foundation

/// Provider choices are scoped to a chat session; changing them never sends.
public enum ChatSettings {
    /// Only the selected profile controls the composer's proactive sign-in row.
    public static func signInProvider(for choice: AgentProviderChoice,
                                      statuses: [AgentProviderChoice: AgentStatus]) -> AgentProvider? {
        guard choice.provider != .local, let status = statuses[choice],
              status.installed, status.authentication == .signedOut else { return nil }
        return choice.provider
    }
    public static func claudeModel(_ model: String) -> String { model.isEmpty || model == "default" || model == "Default (recommended)" ? "opus" : model }
    public static func claudeEffort(_ effort: String?) -> String { effort.flatMap { $0.isEmpty ? nil : $0 } ?? "medium" }
    public static func claudeModels(_ models: [AgentModel]) -> [AgentModel] {
        let reported = models.first { $0.id == "opus" } ?? models.first { $0.id == "default" }
        let efforts = reported?.efforts.isEmpty == false ? reported!.efforts : ["medium"]
        return [.init(id: "opus", name: "Opus (newest)", efforts: efforts)]
            + models.filter { $0.id != "default" && $0.id != "opus" }
    }

    public static func newProvider(lastUsed: AgentProvider?, localAvailable: Bool,
                                   statuses: [AgentProvider: AgentStatus]) -> AgentProvider {
        if let lastUsed { return lastUsed }
        if localAvailable { return .local }
        return [AgentProvider.claude, .codex, .copilot].first {
            statuses[$0]?.installed == true && statuses[$0]?.authentication == .subscription
        } ?? .local
    }

    public static func selecting(model: AgentModel, in session: AgentChatSession) -> AgentChatSession {
        var result = session
        result.model = model.id
        if !model.efforts.contains(result.effort ?? "") { result.effort = nil }
        if session.provider.usesSingleProfile { result.effort = nil }
        return result
    }

    /// Catalogs are provider-scoped; validate every restored selection even
    /// when discovery is cached. Empty catalogs preserve a signed-out choice.
    public static func restoring(_ session: AgentChatSession, models: [AgentModel],
                                 automaticallySelect: Bool = true) -> AgentChatSession {
        if session.provider == .claude {
            var restored = session
            restored.model = claudeModel(session.model)
            restored.effort = claudeEffort(session.effort)
            // A saved explicit Claude model is never silently replaced.
            return restored
        }
        if let model = models.first(where: { $0.id == session.model }) {
            return selecting(model: model, in: session)
        }
        guard automaticallySelect, let first = models.first else { return session }
        return selecting(model: first, in: session)
    }

    public static func contextFraction(_ usage: AgentUsage?) -> Double? {
        guard let used = usage?.contextTokens, let limit = usage?.contextLimit, used >= 0, limit > 0 else { return nil }
        return min(1, Double(used) / Double(limit))
    }
}

public struct AgentTurnTime: Sendable, Equatable {
    public let startedAt: Date
    public let endedAt: Date?
    public init(startedAt: Date, endedAt: Date?) { self.startedAt = startedAt; self.endedAt = endedAt }

    /// "4s", "1m 12s", "1h 3m".
    public static func text(_ interval: TimeInterval) -> String {
        let seconds = max(0, Int(interval.rounded(.down)))
        if seconds < 60 { return "\(seconds)s" }
        if seconds < 3_600 { return "\(seconds / 60)m \(seconds % 60)s" }
        return "\(seconds / 3_600)h \((seconds % 3_600) / 60)m"
    }
}

extension ChatSettings {
    static func compactTokenCount(_ value: Int) -> String {
        value >= 1_000 ? "\(value / 1_000)k" : "\(value)"
    }
}

public enum ChatSidebarStatus: String, Sendable {
    case idle, running, needsYou, finishedUnseen, interrupted, failed
    public init(_ state: ChatState?, unseen: Bool = false) {
        if state?.pendingCards.isEmpty == false { self = .needsYou }
        else if state?.isRunning == true { self = .running }
        else if case .failed = state?.outcome { self = .failed }
        else if case .interrupted = state?.outcome { self = .interrupted }
        else if unseen { self = .finishedUnseen }
        else { self = .idle }
    }
}
