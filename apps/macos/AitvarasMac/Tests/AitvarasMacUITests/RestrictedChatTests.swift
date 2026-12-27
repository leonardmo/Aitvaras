import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// What a restricted chat shows and lets the user change
/// (docs/features/local-models.md, "Restricted chats").
final class RestrictedChatTests: XCTestCase {
    private func chat(_ state: ChatState = .seen, restricted: Bool = true) -> ChatSummary {
        var row = ChatSummary(
            id: "c", projectId: "p", title: "Chat", glyph: "chat", archived: false, agentTitle: "", state: state,
            unseen: false, updatedMs: 1, mode: .ask, sandboxed: true, continuedFrom: nil, continuedAs: [],
            worktree: nil)
        row.restricted = restricted
        return row
    }

    func testTheMarkIsLiftedOnlyBetweenTurns() {
        XCTAssertTrue(RestrictedChat.canLift(chat()))
        XCTAssertTrue(RestrictedChat.canLift(chat(.failed)))
        for state in [ChatState.running, .needsYou, .moving] {
            XCTAssertFalse(RestrictedChat.canLift(chat(state)))
        }
        XCTAssertFalse(RestrictedChat.canLift(chat(restricted: false)))
        XCTAssertTrue(RestrictedChat.help(canLift: false, copy: false).contains("once the turn has ended"))
        // On a copy nothing can be changed, turn or not.
        XCTAssertFalse(RestrictedChat.help(canLift: false, copy: true).contains("once the turn has ended"))
    }

    /// The answer holds for the chat, so the card never says "once".
    @MainActor func testTheQuestionAboutSensitiveMemoriesIsAnsweredForTheChat() {
        var card = ApprovalCardView(
            id: "a", title: "Use sensitive memories in this chat", summary: "Your answer holds for this chat.",
            detail: "{}", projectName: nil, canAllowForProject: false, blocked: nil, createdMs: 1, chat: "c")
        XCTAssertEqual(ApprovalCardBox.allow(card), "Allow once")
        card.forChat = true
        XCTAssertEqual(ApprovalCardBox.allow(card), "Allow in this chat")
        let request = RequestContent(
            tool: card.title, title: card.title, summary: card.summary, detail: card.detail, warnings: []
        ).forChat(true)
        XCTAssertEqual(request.title, card.title)
        XCTAssertEqual(request.reason, card.summary)
        XCTAssertNil(request.detail)
        XCTAssertFalse(request.risky)
    }
}
