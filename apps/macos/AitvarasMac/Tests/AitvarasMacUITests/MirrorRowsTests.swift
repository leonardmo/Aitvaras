import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// Which row the sidebar shows for a chat that is both live somewhere and
/// mirrored here (devices-and-sync.md, "Mirrors").
@MainActor
final class MirrorRowsTests: XCTestCase {
    private func chat(_ id: String, at ms: UInt64 = 1) -> ChatSummary {
        ChatSummary(
            id: id, projectId: "p", title: id, glyph: "chat", archived: false, agentTitle: "Claude Code", state: .seen, unseen: false,
            updatedMs: ms, mode: .auto, sandboxed: true, continuedFrom: nil, continuedAs: [], worktree: nil)
    }

    private func mirror(_ id: String, of owner: String, at ms: UInt64 = 1) -> MirroredChat {
        MirroredChat(chat: chat(id, at: ms), owner: owner, ownerName: "Laptop", branch: nil)
    }

    func testALiveRowWinsWhileItsDeviceIsOnline() {
        let live = [PlacedChat(place: .device("laptop"), chat: chat("a"))]
        let rows = AppSession.merge(live: live, mirrors: [mirror("a", of: "laptop")], online: ["laptop"])
        XCTAssertEqual(rows.map(\.selection), [.chat("a", on: .device("laptop"))])
    }

    /// Then a new chat there gets its own worktree by default.
    func testAChatThatWaitsForTheUserStillWorksInTheFolder() {
        var row = chat("a")
        for state in [ChatState.running, .needsYou] {
            row.state = state
            XCTAssertTrue(row.worksInFolder(of: "p"))
            XCTAssertFalse(row.worksInFolder(of: "other"))
        }
        row.archived = true
        XCTAssertFalse(row.worksInFolder(of: "p"))
        XCTAssertFalse(chat("b").worksInFolder(of: "p"))
    }

    /// The Move sheet offers "Move When This Turn Ends".
    func testAChatMovesDuringATurnButNotWhileItsCardWaits() {
        func canMove(_ state: ChatState) -> Bool {
            var moving = chat("a")
            moving.state = state
            return moving.canMove
        }
        XCTAssertTrue(canMove(.seen))
        XCTAssertTrue(canMove(.running))
        XCTAssertFalse(canMove(.needsYou))
        XCTAssertFalse(canMove(.moving))
        var moving = chat("a")
        XCTAssertTrue(moving.takesMessages)
        moving.state = .moving
        XCTAssertFalse(moving.takesMessages, "a dropped file would land in a draft nobody sees")
    }

    // MARK: A device that took its permission back (#464)

    private func card(_ id: String) -> ApprovalCardView {
        ApprovalCardView(
            id: id, title: "Run a command", summary: "make test", detail: "", warnings: [], projectName: nil,
            canAllowForProject: false, conversation: false, blocked: nil, createdMs: 1, chat: "a")
    }

    /// The laptop is online and runs a chat with a card waiting. Then it
    /// takes back "May use this device": it ends this Mac's screens, so
    /// the last rows it sent stay here and never change again.
    func testADeviceThatTookItsPermissionBackCountsAsAway() {
        XCTAssertEqual(DeviceReach(link: .online, mayUse: true), .current)
        XCTAssertEqual(DeviceReach(link: .online, mayUse: nil), .current, "an older device says nothing")
        XCTAssertEqual(DeviceReach(link: .online, mayUse: false), .notAllowed)
        XCTAssertEqual(DeviceReach(link: .offline, mayUse: false), .offline)
        XCTAssertEqual(DeviceReach(link: .updateNeeded, mayUse: true), .offline)

        // Its running chat's row gives way to the copy, or stays as the
        // last-known row: the same as for an offline device.
        var running = chat("a")
        running.state = .running
        let live = [PlacedChat(place: .device("laptop"), chat: running)]
        let online: Set<String> = DeviceReach(link: .online, mayUse: false) == .current ? ["laptop"] : []
        let rows = AppSession.merge(live: live, mirrors: [mirror("a", of: "laptop")], online: online)
        XCTAssertEqual(rows.map(\.selection), [.mirror("a")])
        XCTAssertEqual(
            AppSession.merge(live: live, mirrors: [], online: online).map(\.selection),
            [.chat("a", on: .device("laptop"))])

        // The row is marked, and says why.
        let marks = RowMarks(device: "Laptop", reach: .notAllowed)
        XCTAssertTrue(marks.away)
        XCTAssertEqual(marks.help(title: "a"), "On Laptop, which doesn't allow this Mac")
        XCTAssertEqual(
            RowMarks(device: "Laptop", copy: true, reach: .notAllowed).help(title: "a"),
            "Copy from Laptop, which doesn't allow this Mac")
        XCTAssertEqual(RowMarks(device: "Laptop", reach: .offline).help(title: "a"), "On Laptop, offline")
        XCTAssertEqual(
            RowMarks(device: "Laptop", reach: .offline, link: .connecting).help(title: "a"), "On Laptop, connecting")
        XCTAssertEqual(
            RowMarks(device: "Laptop", copy: true, reach: .offline, link: .updateNeeded).help(title: "a"),
            "Copy from Laptop, which needs an update")
        XCTAssertEqual(
            RowMarks(device: "Laptop", reach: .offline, link: .updateNeeded, newer: true).help(title: "a"),
            "On Laptop, but this Mac needs an update")
        // As the sidebar makes them, from the device's row.
        let old = DeviceRow(
            id: "laptop", name: "Laptop", hasScreen: true, link: .updateNeeded, appVersion: nil, newer: true, syncsThrough: nil)
        XCTAssertEqual(
            RowMarks(device: "Laptop", reach: .offline, row: old, draft: false).help(title: "a"),
            "On Laptop, but this Mac needs an update")
        XCTAssertEqual(
            RowMarks(device: "Laptop", copy: true, reach: .offline, row: nil, draft: true).help(title: "a"),
            "Copy from Laptop, offline")
        XCTAssertFalse(RowMarks(device: "Laptop", reach: .current).away)
        XCTAssertEqual(RowMarks(draft: true).help(title: "a"), "a")

        // Its waiting cards are gone, and back with the permission.
        // Also when the device goes offline before it gives it back.
        XCTAssertEqual(DeviceReach.waiting([card("1")], mayUse: false).map(\.id), [])
        XCTAssertEqual(DeviceReach.waiting([card("1")], mayUse: true).map(\.id), ["1"])
        XCTAssertEqual(DeviceReach.waiting([card("1")], mayUse: nil).map(\.id), ["1"])
    }

    /// The open chat goes to its copy, as when its device goes offline.
    func testAnOpenChatTurnsIntoItsCopyWhenItsDeviceTakesItsPermissionBack() {
        let online: Set<String> = DeviceReach(link: .online, mayUse: false) == .current ? ["laptop"] : []
        XCTAssertEqual(
            follow(.chat("a", on: .device("laptop")), copy: mirror("a", of: "laptop"), online: online), .go(.mirror("a")))
        XCTAssertEqual(
            follow(.mirror("a"), copy: mirror("a", of: "laptop"), online: online, live: ["laptop"]), .stay,
            "the stale row doesn't pull the copy back")
    }

    func testTheCopyStandsInForAnOfflineDevicesRow() {
        let live = [PlacedChat(place: .device("laptop"), chat: chat("a"))]
        let rows = AppSession.merge(live: live, mirrors: [mirror("a", of: "laptop")], online: [])
        XCTAssertEqual(rows.map(\.selection), [.mirror("a")])
    }

    func testAnOfflineDevicesRowWithoutACopyStays() {
        let live = [PlacedChat(place: .device("laptop"), chat: chat("a"))]
        let rows = AppSession.merge(live: live, mirrors: [], online: [])
        XCTAssertEqual(rows.map(\.selection), [.chat("a", on: .device("laptop"))])
    }

    func testCopiesOfUnpairedDevicesAndThisMacsChatsSortTogether() {
        let live = [PlacedChat(place: .mac, chat: chat("mine", at: 2))]
        let rows = AppSession.merge(
            live: live, mirrors: [mirror("phone", of: "phone", at: 3), mirror("old", of: "phone", at: 1)],
            online: [])
        XCTAssertEqual(rows.map(\.selection), [.mirror("phone"), .chat("mine", on: .mac), .mirror("old")])
    }

    func testAChatThatMovedHereShowsOnceAsThisMacs() {
        let live = [PlacedChat(place: .mac, chat: chat("a"))]
        let rows = AppSession.merge(live: live, mirrors: [mirror("a", of: "laptop")], online: [])
        XCTAssertEqual(rows.map(\.selection), [.chat("a", on: .mac)])
    }

    func testTheSelectedCopyStaysVisibleBeyondTheRecentFive() {
        let rows = (0..<8).map { PlacedChat(place: .device("x"), chat: chat("c\($0)"), mirror: mirror("c\($0)", of: "x")) }
        let shown = ChatNode.visible(ChatNode.tree(rows), showAll: false, selected: .mirror("c7"))
        XCTAssertEqual(shown.count, 6)
        XCTAssertEqual(shown.last?.chat.selection, .mirror("c7"))
    }

    func testNamingDevicesForCopies() {
        XCTAssertEqual(ProjectHeaderMirrors.toggled("b", in: ["a"], on: true), ["a", "b"])
        XCTAssertEqual(ProjectHeaderMirrors.toggled("a", in: ["a", "b"], on: false), ["b"])
        XCTAssertEqual(ProjectHeaderMirrors.toggled("a", in: ["a"], on: true), ["a"])
    }

    func testUncheckingTheLastDeviceTurnsCopiesOff() {
        XCTAssertEqual(ProjectHeaderMirrors.setting(toggling: "a", in: ["a"], on: false), .off)
        XCTAssertEqual(ProjectHeaderMirrors.setting(toggling: "b", in: [], on: true), .selected(devices: ["b"]))
    }

    // MARK: The selection follows its chat's row

    private func follow(
        _ selection: SidebarSelection, here: Bool = false, copy: MirroredChat? = nil,
        online: Set<String> = [], live: Set<String> = []
    ) -> AppSession.Follow {
        AppSession.follow(
            selection, here: here, copy: copy,
            online: { online.contains($0) }, liveOn: { live.contains($0) })
    }

    func testAnOpenLiveChatTurnsIntoItsCopyWhenItsDeviceGoesOffline() {
        XCTAssertEqual(follow(.chat("a", on: .device("laptop")), copy: mirror("a", of: "laptop")), .go(.mirror("a")))
        XCTAssertEqual(follow(.chat("a", on: .device("laptop"))), .stay, "no copy: the last-known row stays")
        XCTAssertEqual(
            follow(.chat("a", on: .device("laptop")), copy: mirror("a", of: "laptop"), online: ["laptop"]), .stay)
    }

    func testAnOpenCopyTurnsLiveWhenItsDeviceIsBack() {
        let copy = mirror("a", of: "laptop")
        XCTAssertEqual(
            follow(.mirror("a"), copy: copy, online: ["laptop"], live: ["laptop"]),
            .go(.chat("a", on: .device("laptop"))))
        XCTAssertEqual(follow(.mirror("a"), copy: copy, online: ["laptop"]), .stay, "its row hasn't come yet")
        XCTAssertEqual(follow(.mirror("a"), copy: copy), .stay)
    }

    func testAnOpenCopyFollowsItsChatHereOrWaitsBeforeLettingGo() {
        XCTAssertEqual(follow(.mirror("a"), here: true), .go(.chat("a", on: .mac)), "moved to this Mac")
        XCTAssertEqual(follow(.mirror("a"), here: true, copy: mirror("a", of: "laptop")), .go(.chat("a", on: .mac)))
        XCTAssertEqual(follow(.mirror("a")), .recheck, "deleted, or the arrival is still on its way")
        XCTAssertEqual(follow(.chat("a", on: .mac)), .stay)
    }
}
