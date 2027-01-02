import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// Deleting a chat asks in a dialog where the user is (launch-and-notices.md,
/// "Before something can't be undone").
@MainActor
final class ChatDeletionTests: XCTestCase {
    private func deletion(
        _ state: ChatState = .seen, device: String = "this Mac", away: String? = nil, subchats: Bool = false,
        command: Bool = false
    ) -> ChatDeletion {
        ChatDeletion(name: "Plans", state: state, device: device, away: away, subchats: subchats, command: command)
    }

    func testItSaysWhatIsLostAndWhere() {
        let here = deletion()
        XCTAssertEqual(here.title, "Delete “Plans”?")
        XCTAssertEqual(here.lost, "Its messages and attached files are deleted on this Mac, and every copy with them.")
        XCTAssertEqual([here.action, here.note], ["Delete", nil])
        XCTAssertTrue(here.possible && !here.stops)
        XCTAssertEqual(
            deletion(device: "Home server", subchats: true).lost,
            "Its messages and attached files are deleted on Home server, and every copy with them. Its subchats stay.")
    }

    func testAWorkingChatIsStoppedFirst() {
        for state in [ChatState.running, .needsYou] {
            let working = deletion(state)
            XCTAssertEqual(working.action, "Stop and Delete")
            XCTAssertEqual(working.note, "It is still working and is stopped first.")
            XCTAssertTrue(working.stops && working.possible)
        }
    }

    /// Its command ends with the chat (terminal-panel.md), also when no turn runs.
    func testACommandThatStillRunsIsNamed() {
        let quiet = deletion(command: true)
        XCTAssertEqual(quiet.note, "The command that still runs in it is stopped too.")
        XCTAssertEqual(quiet.action, "Delete")
        XCTAssertFalse(quiet.stops)
        XCTAssertEqual(
            deletion(.running, command: true).note,
            "It is still working and is stopped first. The command that still runs in it is stopped too.")
        XCTAssertEqual(
            deletion(away: "Home server is offline", command: true).note,
            "Home server is offline, so the chat can't be deleted now.")
    }

    func testAnOfflineDeviceOrAMoveIsSaidAtOnce() {
        let away = deletion(.running, device: "Home server", away: "Home server is offline")
        XCTAssertEqual(away.note, "Home server is offline, so the chat can't be deleted now.")
        XCTAssertEqual(away.action, "Delete")
        XCTAssertFalse(away.possible)
        XCTAssertFalse(deletion(.moving).possible)
    }
}
