import AitvarasCore
import XCTest
@testable import AitvarasMacUI

/// How the sidebar groups chat search hits.
@MainActor
final class SidebarSearchTests: XCTestCase {
    /// A copy of a chat whose project was deleted elsewhere still shows
    /// when it matches, after the projects.
    func testHitsInChatsWithoutAProjectAreListed() {
        var model = GallerySample.sidebar
        model.unfiledChats = model.projects.remove(at: 2).chats
        let groups = model.matchGroups { ["c1", "c10"].contains($0.chat.id) }
        XCTAssertEqual(groups.map(\.title), ["Website", "Chats without a project"])
        XCTAssertEqual(groups.map { $0.chats.map(\.chat.id) }, [["c1"], ["c10"]])
        XCTAssertTrue(model.matchGroups { _ in false }.isEmpty)
    }
}
