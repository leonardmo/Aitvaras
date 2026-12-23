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

    /// A Save on its way may be what took the message out of the queue:
    /// its answer decides.
    func testNothingIsKeptWhileASaveIsOnItsWayOrWentThrough() {
        let edit = editing()
        edit.draft = "Rewritten"
        edit.saveSent()
        XCTAssertNil(edit.changed(chat: "chat", queue: []))
        XCTAssertEqual(edit.id, "a", "open until the Save answers")
        edit.finish("a")
        XCTAssertNil(edit.id)
        XCTAssertNil(edit.changed(chat: "chat", queue: []))
    }

    /// The device was out of reach for the Save, the lease ended there and
    /// the original went out: the rewrite isn't lost.
    func testTypedTextIsKeptWhenTheMessageLeavesAfterAFailedSave() {
        let edit = editing()
        edit.draft = "Rewritten"
        edit.saveSent()
        XCTAssertNil(edit.saveFailed("a"), "still queued: the editor stays open")
        XCTAssertEqual(edit.id, "a")
        edit.draft = "Rewritten again"
        XCTAssertEqual(edit.changed(chat: "chat", queue: []), "Rewritten again")
        XCTAssertNil(edit.id)
    }

    func testTypedTextIsKeptWhenTheMessageLeftDuringAFailedSave() {
        let edit = editing()
        edit.draft = "Rewritten"
        XCTAssertNil(edit.changed(chat: "chat", queue: ["a"]))
        edit.saveSent()
        XCTAssertNil(edit.changed(chat: "chat", queue: []), "the Save may have sent it")
        XCTAssertEqual(edit.saveFailed("a"), "Rewritten")
        XCTAssertNil(edit.id)
    }

    /// A slow Save's answer arrives after the next edit began.
    func testALateAnswerDoesntEndAnotherEdit() {
        let edit = editing()
        edit.draft = "Rewritten"
        edit.finish("earlier")
        XCTAssertNil(edit.saveFailed("earlier"))
        XCTAssertEqual(edit.id, "a")
        XCTAssertEqual(edit.draft, "Rewritten")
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
        edit.finish("a")
        await edit.renew()
        XCTAssertEqual(sent.count, 1, "nothing after Save or Cancel")
    }
}
