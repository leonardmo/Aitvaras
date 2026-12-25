import AitvarasCore
import Foundation
import Observation

/// How large each model's context is, for the model picker. The CLIs don't
/// list it; they report it with a turn, so a model's size is known once a
/// chat ran on it, and remembered from then on.
@Observable
@MainActor
final class ContextSizes {
    private(set) var tokens: [String: UInt64]
    @ObservationIgnored private let defaults: UserDefaults
    private static let key = "modelContextSizes"

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let stored = defaults.dictionary(forKey: Self.key) as? [String: NSNumber] ?? [:]
        tokens = stored.mapValues(\.uint64Value)
    }

    func size(of model: String, agent: ChatAgent) -> UInt64? { tokens[Self.name(agent, model)] }

    /// A turn reported `window` for `model`. Nothing for the CLI's unnamed
    /// default: which model that is can change.
    func note(_ window: UInt64, model: String, agent: ChatAgent) {
        guard window > 0, !model.isEmpty, tokens[Self.name(agent, model)] != window else { return }
        tokens[Self.name(agent, model)] = window
        defaults.set(tokens.mapValues { NSNumber(value: $0) }, forKey: Self.key)
    }

    private static func name(_ agent: ChatAgent, _ model: String) -> String { "\(agent)/\(model)" }

    /// "200k", "1M".
    nonisolated static func text(_ tokens: UInt64) -> String {
        if tokens >= 1_000_000 {
            let millions = Double(tokens) / 1_000_000
            return millions == millions.rounded() ? "\(Int(millions))M" : String(format: "%.1fM", millions)
        }
        return "\(Int((Double(tokens) / 1000).rounded()))k"
    }
}
