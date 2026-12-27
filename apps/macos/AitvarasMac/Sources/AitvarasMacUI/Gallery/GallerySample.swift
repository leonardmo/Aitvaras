import AitvarasCore
import Foundation

/// The catalog's fictional chats.
@MainActor
enum GallerySample {
    static let now = Date(timeIntervalSince1970: 1_800_000_000)
    static let appearance = Appearance(defaults: UserDefaults(suiteName: "gallery-sample") ?? .standard) { _ in }

    static var sidebar: SidebarModel {
        SidebarModel(
            projects: [
                project("website", "Website", "globe", [
                    chat("c1", "Fix flaky sync test", "bug", .running),
                    chat("c2", "Draft release notes", "document", .needsYou),
                    chat("c3", "Branch cleanup", "branch", .seen, days: 2),
                    chat("c4", "Update the changelog", "note", .seen, days: 3),
                    chat("c5", "Speed up the search", "search", .seen, days: 9),
                    chat("c6", "Old launch plan", "flag", .seen, days: 30),
                ]),
                project("garden", "Garden planner", "house", [
                    chat("c7", "Plan the week", "calendar", .finished),
                    chat("c8", "Usage chart for the dashboard", "chart", .failed),
                    chat("c9", "Migrate build script", "terminal", .stopped),
                ]),
                project("recipes", "Recipes app", "food", [chat("c10", "Import recipes", "food", .needsYou)]),
                project("photos", "Photo album", "photo", [
                    chat("c11", "Sort by place", "photo", .running), chat("c12", "Find doubles", "search", .running),
                ]),
                project("travel", "Travel 2027", "trip", []),
            ],
            selection: .chat("c1"), waiting: 1,
            marks: { RowMarks(draft: $0.chat.id == "c5") }, now: now)
    }

    static func project(_ id: String, _ name: String, _ glyph: String, _ chats: [PlacedChat]) -> SidebarModel.Project {
        SidebarModel.Project(
            row: ProjectRow(
                id: id, name: name, isGeneral: false, folder: nil, mode: nil, storage: nil, runsOn: nil,
                mirrors: nil, glyph: glyph),
            chats: chats)
    }

    static func chat(
        _ id: String, _ title: String, _ glyph: String, _ state: ChatState, days: Double = 0, parent: String? = nil
    ) -> PlacedChat {
        PlacedChat(
            place: .mac,
            chat: ChatSummary(
                id: id, projectId: "", title: title, glyph: glyph, archived: false, agentTitle: "Claude Code",
                state: state, unseen: false,
                updatedMs: UInt64((now.timeIntervalSince1970 - days * 86_400 - 60) * 1000), mode: .auto,
                sandboxed: true, continuedFrom: nil, continuedAs: [], worktree: nil, keepAwake: false, parent: parent))
    }
}
