import AitvarasCore

extension ChatSummary {
    /// The chat's mark: an open proposal needs the user as much as a card
    /// of a running turn does, and outlives the turn. A running turn that
    /// doesn't get on says so.
    var dot: DotState { DotState(chat: state, proposalWaits: proposalWaits, stuck: stuck != nil) }
}

extension DotState {
    init(chat state: ChatState, proposalWaits: Bool, stuck: Bool = false) {
        self = proposalWaits ? .needsYou : stuck && state == .running ? .stuck : DotState(state)
    }

    /// A folded project's circle looks like its chats' marks.
    init(_ project: ProjectStatusKind?) {
        self = switch project {
        case .needsYou: .needsYou
        case .failed: .failed
        case .stuck: .stuck
        case .running: .running
        case .finished: .finished
        case nil: .seen
        }
    }
}
