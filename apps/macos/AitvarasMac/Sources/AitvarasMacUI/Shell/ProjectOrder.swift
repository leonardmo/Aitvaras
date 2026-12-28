import AitvarasCore
import AitvarasTokens
import SwiftUI
import UniformTypeIdentifiers

/// Projects dragged into another order (shell-and-sidebar.md, "The user's
/// order").
struct ProjectOrder: Equatable {
    /// The one that is dragged, and the box it would take the place of.
    var dragged: String?
    var target: String?

    /// Its own type, so that text or a file dropped on the sidebar moves
    /// nothing.
    static let type = UTType(exportedAs: "app.aitvaras.project")

    /// The edge of `project`'s box where the dragged one would land: below it
    /// on the way down, above it on the way up. General stays first.
    func edge(of project: String, in projects: [String]) -> VerticalEdge? {
        guard let dragged, target == project, dragged != project,
              let from = projects.firstIndex(of: dragged), let to = projects.firstIndex(of: project)
        else { return nil }
        return to > from || to == 0 ? .bottom : .top
    }

    /// The projects whose place this one takes with Move Up and Move Down.
    static func neighbors(of project: String, in rows: [ProjectRow]) -> (up: String?, down: String?) {
        let others = rows.filter { !$0.isGeneral }.map(\.id)
        guard let at = others.firstIndex(of: project) else { return (nil, nil) }
        return (at > 0 ? others[at - 1] : nil, at + 1 < others.count ? others[at + 1] : nil)
    }
}

/// Lets a project's heading be dragged. General has no other place.
struct ProjectDrag: ViewModifier {
    let project: ProjectRow
    @Binding var order: ProjectOrder

    func body(content: Content) -> some View {
        if project.isGeneral {
            content
        } else {
            content.onDrag {
                order = ProjectOrder(dragged: project.id)
                let item = NSItemProvider()
                item.registerDataRepresentation(
                    forTypeIdentifier: ProjectOrder.type.identifier, visibility: .ownProcess
                ) { done in
                    done(Data(), nil)
                    return nil
                }
                return item
            }
        }
    }
}

/// Takes a dragged project, and shows at which edge it lands.
struct ProjectDropPlace: ViewModifier {
    let project: String
    let projects: [String]
    @Binding var order: ProjectOrder
    let move: (_ project: String, _ target: String) -> Void

    func body(content: Content) -> some View {
        let edge = order.edge(of: project, in: projects)
        content
            .overlay(alignment: edge == .top ? .top : .bottom) {
                Capsule()
                    .fill(AitvarasTokens.Color.Accent.primary)
                    .frame(height: AitvarasTokens.Space.xxs)
                    // In the middle of the gap between two boxes.
                    .offset(y: (edge == .top ? -1 : 1) * ((AitvarasTokens.Space.sm + AitvarasTokens.Space.xxs) / 2))
                    .opacity(edge == nil ? 0 : 1)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
            .onDrop(of: [ProjectOrder.type], delegate: Drop(place: self))
    }

    struct Drop: DropDelegate {
        let place: ProjectDropPlace

        func dropEntered(info _: DropInfo) { place.order.target = place.project }

        func dropExited(info _: DropInfo) {
            // The next box may have been entered already.
            if place.order.target == place.project { place.order.target = nil }
        }

        func dropUpdated(info _: DropInfo) -> DropProposal? { DropProposal(operation: .move) }

        func performDrop(info _: DropInfo) -> Bool {
            defer { place.order = ProjectOrder() }
            guard let dragged = place.order.dragged, dragged != place.project else { return false }
            place.move(dragged, place.project)
            return true
        }
    }
}
