import AitvarasCore
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// Dragging projects into another order (shell-and-sidebar.md, "The user's
/// order").
@MainActor
final class ProjectOrderTests: XCTestCase {
    private let ids = ["general", "a", "b", "c"]

    func testTheLineShowsWhereItLands() {
        func edge(_ dragged: String?, over target: String, of project: String) -> VerticalEdge? {
            ProjectOrder(dragged: dragged, target: target).edge(of: project, in: ids)
        }
        XCTAssertEqual(edge("a", over: "c", of: "c"), .bottom, "down: after it")
        XCTAssertEqual(edge("c", over: "a", of: "a"), .top, "up: before it")
        XCTAssertEqual(edge("c", over: "general", of: "general"), .bottom, "General stays first")
        XCTAssertNil(edge("a", over: "c", of: "b"), "only at the box under the pointer")
        XCTAssertNil(edge("a", over: "a", of: "a"))
        XCTAssertNil(edge(nil, over: "a", of: "a"))
        XCTAssertNil(edge("gone", over: "a", of: "a"))
    }

    func testMoveUpAndDownStopAtTheEnds() {
        func row(_ id: String, general: Bool = false) -> ProjectRow {
            ProjectRow(id: id, name: id, isGeneral: general, folder: nil, mode: nil, storage: nil, runsOn: nil, mirrors: nil)
        }
        let rows = [row("general", general: true), row("a"), row("b")]
        let first = ProjectOrder.neighbors(of: "a", in: rows)
        XCTAssertNil(first.up)
        XCTAssertEqual(first.down, "b")
        let last = ProjectOrder.neighbors(of: "b", in: rows)
        XCTAssertEqual(last.up, "a")
        XCTAssertNil(last.down)
        XCTAssertNil(ProjectOrder.neighbors(of: "general", in: rows).down)
    }
}
