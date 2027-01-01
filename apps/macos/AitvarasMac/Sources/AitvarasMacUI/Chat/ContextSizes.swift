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

    /// Chats whose size is still their former model's, and how many turns
    /// have to end until it is the new one's.
    @ObservationIgnored private var waits: [String: Int] = [:]
    /// The chat on screen: whether a turn runs, and what that turn, or the
    /// last one seen, began on.
    @ObservationIgnored private var shown: (chat: String, working: Bool, agent: ChatAgent?, model: String)?

    /// Another model or agent was picked for `chat`; a turn that runs still
    /// ends on the old one.
    func changed(_ chat: String, working: Bool) { waits[chat] = working ? 2 : 1 }

    /// How the chat on screen is now; nil: none is. The CLI tells how large
    /// the context is as a turn ends, for the model it began on.
    func shows(_ now: (chat: String, working: Bool, window: UInt64?, agent: ChatAgent?, model: String)?) {
        guard let now else { return shown = nil }
        let before = shown?.chat == now.chat ? shown?.working : nil
        if before == nil || (now.working && before == false) {
            shown = (now.chat, now.working, now.agent, now.model)
        }
        shown?.working = now.working
        guard !now.working else { return }
        if before == true, let left = waits[now.chat] { waits[now.chat] = left > 1 ? left - 1 : nil }
        guard waits[now.chat] == nil, let window = now.window, let agent = shown?.agent, agent != .pi else { return }
        note(window, model: shown?.model ?? "", agent: agent)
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
