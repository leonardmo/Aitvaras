import AitvarasCore

extension ChatSummary {
    /// The chat's mark: an open proposal needs the user as much as a card
    /// of a running turn does, and outlives the turn.
    var dot: DotState { DotState(chat: state, proposalWaits: proposalWaits) }
}

extension DotState {
    init(chat state: ChatState, proposalWaits: Bool) {
        self = proposalWaits ? .needsYou : DotState(state)
    }
}
