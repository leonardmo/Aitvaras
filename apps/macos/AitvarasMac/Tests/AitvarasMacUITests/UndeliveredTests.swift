import AitvarasCore
import XCTest

@testable import AitvarasMacUI

@MainActor
final class UndeliveredTests: XCTestCase {
    private func row(_ text: String, files: UInt32) -> UndeliveredRow {
        UndeliveredRow(id: "m", text: text, line: "For “Garden” on Server: the chat was deleted or moved", files: files, atMs: 1)
    }

    func testARowSaysWhatTheUserWroteAndItsFiles() {
        XCTAssertEqual(row("Plant the tomatoes", files: 0).title, "Plant the tomatoes")
        XCTAssertEqual(row("Plant the tomatoes", files: 1).title, "Plant the tomatoes\n1 file")
        XCTAssertEqual(row("", files: 2).title, "2 files")
    }

    func testItsNotificationLeadsToActivity() {
        let notice = NotificationRequest(
            id: "undelivered-c", title: "Message not delivered", body: "", needsYou: false, chat: nil, silent: false)
        XCTAssertEqual(NoticeTarget.of(notice), .activity)
        XCTAssertEqual(NoticeTarget.read(NoticeTarget.info(.activity)), .activity)
        XCTAssertNil(NoticeTarget.read(["page": "somewhere"]))
    }

    func testASkillAloneIsAskedForByItsName() {
        var skill = GallerySample.skill
        XCTAssertEqual(skill.question, "Change the skill “release-notes”?")
        skill.changes[0].skill?.replaces = false
        XCTAssertEqual(skill.question, "Add the skill “release-notes”?")
        skill.changes += GallerySample.proposal.changes
        XCTAssertEqual(skill.question, "Change your configuration?")
    }
}
