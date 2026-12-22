import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// Switching the agent in a running chat (#282): the Model menu's dot and
/// tooltips, the catch-up line, the over-budget card and the Caught up row.
@MainActor
final class AgentSwitchTests: XCTestCase {
    private func handover(messages: UInt64 = 212, tokens: UInt64 = 80_000, over: Bool = true) -> HandoverView {
        HandoverView(
            from: .claudeCode, to: .codex, messages: messages, tokens: tokens, budget: 50_000, overBudget: over,
            everything: true, card: nil)
    }

    func testTheMenuSaysWhatSwitchingDoes() {
        let agents: [ChatAgent] = [.claudeCode, .codex]
        let resumes = AgentSwitch.of(
            agents, running: .codex, sessions: [BackendSessionView(agent: .claudeCode, newMessages: 12)],
            handover: nil)
        XCTAssertEqual(resumes, [.claudeCode: AgentSwitch(hasSession: true, messages: 12)])
        XCTAssertEqual(resumes[.claudeCode]?.summary, "Has a session, 12 new")

        let fresh = AgentSwitch.of(agents, running: .claudeCode, sessions: [], handover: nil)
        XCTAssertEqual(fresh[.codex]?.summary, "Starts fresh", "unknown until it's picked")
        let pending = AgentSwitch.of(agents, running: .claudeCode, sessions: [], handover: handover())
        XCTAssertEqual(pending[.codex]?.summary, "Starts fresh, 212 messages")
        XCTAssertEqual(resumes[.claudeCode]?.short, "12 new")
        XCTAssertEqual(fresh[.codex]?.short, "Fresh")
        XCTAssertEqual(AgentSwitch(hasSession: true, messages: 0).short, "Up to date")
        XCTAssertNil(pending[.claudeCode], "the agent the chat runs on has no dot")
    }

    func testTheCatchUpLineAndCardNameTheCount() {
        XCTAssertEqual(
            CatchUpLine.text(handover(over: false)),
            "Codex catches up on 212 messages (about 80k tokens) with your next message")
        XCTAssertEqual(
            CatchUpLine.text(handover()),
            "Codex catches up on 212 messages (about 80k tokens) with your next message, more than it takes at once")
        XCTAssertEqual(
            CatchUpLine.text(handover(messages: 1, tokens: 120, over: false)),
            "Codex catches up on 1 message (about 120 tokens) with your next message")
        XCTAssertEqual(
            HandoverCard.title(handover()),
            "Codex hasn't seen 212 messages (about 80k tokens), more than the 50k it takes at once.")
    }

    func testCaughtUpShowsTheHandoverAndOpensTheTranscript() {
        var opened: String?
        var toggled = false
        let item = TranscriptItem.caughtUp(
            text: "Caught up on 3 messages, shortened", handover: "This chat switched from Claude Code to Codex.",
            file: "/tmp/chat/transcript.md")
        let actions = TranscriptActions(openFile: { opened = $0 })
        let folded = TranscriptLayouts.layout(item, actions: actions) { toggled = true }
        XCTAssertEqual(folded.parts.count, 1)
        guard case .line(let line) = folded.parts.first else { return XCTFail("Missing line") }
        XCTAssertEqual(line.button?.title, "Show")
        line.button?.action()
        XCTAssertTrue(toggled)
        let expanded = TranscriptLayouts.layout(item, actions: actions, expanded: true)
        XCTAssertGreaterThan(expanded.height(width: 420), folded.height(width: 420))
        guard case .buttons(let buttons) = expanded.parts.last else { return XCTFail("Missing link") }
        buttons.first?.action()
        XCTAssertEqual(opened, "/tmp/chat/transcript.md")

        // A chat on another device: its file isn't on this Mac.
        let remote = TranscriptLayouts.layout(item, actions: TranscriptActions(), expanded: true)
        XCTAssertEqual(remote.parts.count, 2)
    }
}
