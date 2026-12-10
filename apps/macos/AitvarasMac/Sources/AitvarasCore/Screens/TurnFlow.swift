import Foundation

extension TranscriptLive {
    /// Live state without a queue, a stopped row or a wake-up.
    public init(state: ChatState) {
        self.init(state: state, queue: [], stop: nil, nextWakeupMs: nil)
    }
}
