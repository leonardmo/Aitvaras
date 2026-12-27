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

    /// The core words them; the menu gives each account its own.
    func testTheMenuSaysWhatSwitchingDoes() {
        let options = AgentOption.all(ChatAgent.all, accounts: ComposerSection.accounts, models: [:]) + [.local]
        let notes = AgentSwitch.notes(
            options, current: "claude@work",
            sessions: [BackendSessionView(agent: .claudeCode, newMessages: 12, account: "claude")], handover: nil)
        XCTAssertEqual(notes["claude"]?.short, "12 new")
        XCTAssertEqual(notes["claude"]?.full, "Has a session, 12 new")
        XCTAssertNil(notes["claude@work"], "the account the chat runs on has none")
        for other in ["codex", "codex@work", "pi"] { XCTAssertEqual(notes[other]?.short, "New here", other) }
    }

    /// The first account was removed: the others keep their notes.
    func testAnAdditionalAccountHasItsNoteWithoutTheFirst() {
        let left = ComposerSection.accounts.filter { $0.id != "claude" }
        let notes = AgentSwitch.notes(
            AgentOption.all(ChatAgent.all, accounts: left, models: [:]), current: "codex", sessions: [],
            handover: nil)
        XCTAssertEqual(Set(notes.keys), ["claude@work", "codex@work"])
    }

    func testTheTitleNamesTheAccountInFull() {
        let choice = ModelChoice(agent: .claudeCode, model: "sonnet", effort: "high", account: "claude@work")
        XCTAssertEqual(
            choice.title(in: ComposerSection.models[.claudeCode] ?? [], account: "Claude Code (Work)"),
            "Claude Code (Work), Sonnet, High")
    }

    func testAStopNamesItsLimit() {
        let limit = UsageLimitOptions(autoContinue: false, continuesAtMs: nil, keepAwake: false, continueWith: [])
        XCTAssertEqual(StopRow.limitTitle(limit, reason: "Weekly limit reached"), "Weekly limit reached.")
        XCTAssertEqual(StopRow.limitTitle(limit, reason: ""), "Usage limit reached.")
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
