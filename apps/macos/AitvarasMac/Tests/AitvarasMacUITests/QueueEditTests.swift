import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// The edit of a queued message (#463): what was typed isn't lost when the
/// message leaves the queue under the editor, and the hold is given back
/// when the editor goes away.
@MainActor
final class QueueEditTests: XCTestCase {
    private var sent: [TurnAction] = []

    private func editing(_ text: String = "Original") -> QueueEdit {
        let edit = QueueEdit()
        edit.begin(id: "a", text: text, chat: "chat") { [weak self] action in
            self?.sent.append(action)
        }
        return edit
    }

    private func settle() async throws {
        for _ in 0..<50 where sent.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
    }

    /// The strip that shows the queue is gone with its last message, so the
    /// composer asks the edit.
    func testTypedTextIsKeptWhenTheOnlyQueuedMessageLeaves() {
        let edit = editing()
        edit.draft = "Rewritten"
        XCTAssertNil(edit.changed(chat: "chat", queue: ["a"]), "still queued")
        XCTAssertEqual(edit.id, "a")
        XCTAssertEqual(edit.changed(chat: "chat", queue: []), "Rewritten")
        XCTAssertNil(edit.id)
        XCTAssertNil(edit.changed(chat: "chat", queue: []), "only once")
    }

    func testTypedTextIsKeptWhenTheMessageLeavesBeforeOthers() {
        let edit = editing()
        edit.draft = "Rewritten"
        XCTAssertEqual(edit.changed(chat: "chat", queue: ["b"]), "Rewritten")
    }

    func testNothingIsKeptOfAnUnchangedOrEmptyEdit() {
        let same = editing()
        XCTAssertNil(same.changed(chat: "chat", queue: []))
        XCTAssertNil(same.id)
        let empty = editing()
        empty.draft = "  "
        XCTAssertNil(empty.changed(chat: "chat", queue: []))
    }

    /// The saved text may have gone out although no answer came: in the
    /// message field it would be sent twice.
    func testNothingIsKeptOnceSaveWasSent() {
        let edit = editing()
        edit.draft = "Rewritten"
        edit.saveSent()
        XCTAssertNil(edit.changed(chat: "chat", queue: []))
        XCTAssertNil(edit.id)
    }

    func testAnotherChatGivesTheMessageBackAndKeepsNothing() async throws {
        let edit = editing()
        edit.draft = "Rewritten"
        XCTAssertNil(edit.changed(chat: "other", queue: ["a"]), "not into the other chat's field")
        XCTAssertNil(edit.id)
        try await settle()
        XCTAssertEqual(sent, [.releaseQueued(id: "a")])
    }

    func testAnEditorThatGoesAwayGivesTheMessageBackOnce() async throws {
        let edit = editing()
        edit.abandon()
        edit.abandon()
        try await settle()
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(sent, [.releaseQueued(id: "a")])
    }

    func testRenewingHoldsTheMessageAgainWhileTheEditorIsOpen() async {
        let edit = editing()
        await edit.renew()
        XCTAssertEqual(sent, [.holdQueued(id: "a")])
        edit.finish()
        await edit.renew()
        XCTAssertEqual(sent.count, 1, "nothing after Save or Cancel")
    }
}
