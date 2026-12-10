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
        let shown = SidebarView.visible(rows, showAll: false, selected: .mirror("c7"))
        XCTAssertEqual(shown.count, 6)
        XCTAssertEqual(shown.last?.selection, .mirror("c7"))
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
