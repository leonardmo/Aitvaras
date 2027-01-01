import AitvarasCore
import Foundation
import Observation

/// The Memory page (D20; pages.md, "Memory"): the core's rows for the
/// current filters, and the user's actions on memories. The core owns the
/// state; this keeps the filters the page shows and forwards changes.
@MainActor
@Observable
public final class MemoryModel {
    public let rows = KeyedList<MemoryPatch>()
    /// The page's three filters and search. Changing them asks the core for
    /// the other rows.
    public var filter = MemoryModel.defaultFilter {
        didSet {
            guard filter != oldValue else { return }
            subscription?.setFilter(filter: filter)
        }
    }
    /// The memory whose edit sheet is open.
    public var editing: MemoryRow?
    /// The add sheet is open.
    public var adding = false

    struct EraseConfirmation: Identifiable {
        let id: String
        /// The memory itself, so the user sees which one goes.
        let text: String
    }

    var eraseConfirmation: EraseConfirmation?
    private var requestingErase = false
    var submittingErase = false

    public static let defaultFilter = MemoryFilter(scope: .all, state: .inUse, kind: .all, search: "")

    @ObservationIgnored private let core: AitvarasCore
    /// Says what went wrong (the session's error banner).
    @ObservationIgnored var report: @MainActor (Error) -> Void = { _ in }
    @ObservationIgnored private var subscription: MemoryScreenSubscription?

    /// Subscribes for the session's lifetime, like Settings: closing and
    /// subscribing again could let a batch already on its way to the main
    /// thread land after the new subscription's reset.
    init(core: AitvarasCore) {
        self.core = core
        subscription = core.subscribeMemories(filter: filter, listener: PatchFeed<MemoryPatch> { [weak self] in
            guard let self else { return }
            self.rows.apply($0)
            if let editing = self.editing,
                !self.rows.rows.contains(where: { $0.key == "memory:\(editing.id)" }) {
                self.editing = nil
            }
        })
    }

    func close() async {
        let closing = subscription
        subscription = nil
        await closing?.close()
    }

    // MARK: Sections

    /// Rows of one section, in the core's order.
    public struct Section: Identifiable {
        public let id: MemorySection
        public let rows: [MemoryPageRow]
    }

    /// The rows grouped by section; the core sends each section's rows
    /// together.
    public var sections: [Section] {
        var sections: [Section] = []
        for row in rows.rows {
            if let last = sections.last, last.id == row.section {
                sections[sections.count - 1] = Section(id: last.id, rows: last.rows + [row])
            } else {
                sections.append(Section(id: row.section, rows: [row]))
            }
        }
        return sections
    }

    public static func title(of section: MemorySection) -> String {
        switch section {
        case .recentChanges: "Recent changes"
        case .alwaysKnown: "Always known"
        case .memories: "Memories"
        case .archived: "Archived"
        case .trash: "Trash"
        }
    }

    // MARK: Actions

    func prepareEditor(_ row: MemoryRow) {
        var visible = Self.defaultFilter
        if case .archived = row.state { visible.state = .archived }
        filter = visible
        editing = row
    }

    func add(_ input: NewMemoryInput) async throws {
        _ = try await core.addMemory(input: input)
    }

    func save(_ memory: MemoryRow, _ input: MemoryEditInput) async throws {
        try await core.editMemory(memoryId: memory.id, input: input)
    }

    public func edit(_ memory: MemoryRow, _ input: MemoryEditInput) {
        let id = memory.id
        perform { try await $0.editMemory(memoryId: id, input: input) }
    }

    public func setAlwaysKnown(_ memory: MemoryRow, _ on: Bool) {
        edit(memory, MemoryEditInput(title: nil, text: nil, scope: nil, alwaysKnown: on, sensitive: nil))
    }

    /// "Local Models Only": the sensitive flag. Only the user takes it off.
    public func setLocalModelsOnly(_ memory: MemoryRow, _ on: Bool) {
        edit(memory, MemoryEditInput(title: nil, text: nil, scope: nil, alwaysKnown: nil, sensitive: on))
    }

    public func trash(_ memory: MemoryRow) {
        let id = memory.id
        perform { try await $0.trashMemory(memoryId: id) }
    }

    public func restore(_ memory: MemoryRow) {
        let id = memory.id
        perform { try await $0.restoreMemory(memoryId: id) }
    }

    /// Requests the policy card before showing the permanent deletion dialog.
    public func erase(_ memory: MemoryRow) {
        guard !requestingErase else { return }
        requestingErase = true
        let memoryId = memory.id
        let listener = MemoryEraseDialog { [weak self] cardId in
            self?.eraseConfirmation = EraseConfirmation(id: cardId, text: memory.text)
        }
        Task {
            defer {
                eraseConfirmation = nil
                requestingErase = false
            }
            do {
                _ = try await core.eraseMemory(memoryId: memoryId, listener: listener)
            } catch {
                report(error)
            }
        }
    }

    func answerErase(_ card: EraseConfirmation, approve: Bool) {
        guard !submittingErase else { return }
        submittingErase = true
        Task {
            defer { submittingErase = false }
            do {
                if approve {
                    try await core.approve(cardId: card.id, forProject: false)
                } else {
                    try await core.deny(cardId: card.id, reason: nil)
                }
            } catch {
                report(error)
            }
        }
    }

    public func undo(_ change: MemoryChangeRow) {
        undo(memoryId: change.memoryId, changeId: change.id)
    }

    public func undo(memoryId: String, changeId: String) {
        perform { try await $0.undoMemoryChange(memoryId: memoryId, changeId: changeId) }
    }

    /// The memory's history for the edit sheet, newest first; empty when
    /// it failed (the banner says why).
    public func history(of memory: MemoryRow) async -> [MemoryChangeRow] {
        do {
            return try await core.memoryHistory(memoryId: memory.id)
        } catch {
            report(error)
            return []
        }
    }

    private func perform(_ action: @escaping @Sendable (AitvarasCore) async throws -> Void) {
        let core = core
        Task {
            do {
                try await action(core)
            } catch {
                report(error)
            }
        }
    }
}

private final class MemoryEraseDialog: MemoryEraseListener {
    let present: @MainActor @Sendable (String) -> Void

    init(present: @escaping @MainActor @Sendable (String) -> Void) {
        self.present = present
    }

    func confirm(cardId: String, summary: String) {
        Task { @MainActor in present(cardId) }
    }
}

/// How memory rows and changes read (pages.md, "Memory").
enum MemoryWords {
    /// "From “Plan the week”", "You added it", "Added by Aitvaras".
    static func source(_ actor: MemoryActorView) -> String {
        switch actor {
        case .you: "You added it"
        case .agent(_, _, let title): "From " + chat(title)
        case .cleanup: "Added by Aitvaras"
        }
    }

    /// Who made a change: "You", "Claude in “Plan the week”", "Cleanup".
    static func by(_ actor: MemoryActorView) -> String {
        switch actor {
        case .you: "You"
        case .agent(let agent, _, let title): agentName(agent) + " in " + chat(title)
        case .cleanup: "Cleanup"
        }
    }

    static func agentName(_ agent: String) -> String {
        switch agent {
        case "claude": "Claude"
        case "codex": "Codex"
        case "pi": "Local model"
        default: agent
        }
    }

    private static func chat(_ title: String?) -> String {
        title.map { "“\($0)”" } ?? "a chat on another device"
    }

    /// "Moved to trash: “The trip starts on May 3”".
    static func change(_ change: MemoryChangeRow) -> String {
        let what: String = switch change.kind {
        case .saved: "Saved"
        case .changed: changed(change.fields)
        case .archived: "Archived"
        case .trashed: "Moved to trash"
        case .restored: "Restored"
        case .undone: "Undone"
        case .other: "Changed"
        }
        return what + ": " + (change.title.map { "“\($0)”" } ?? "Erased")
    }

    private static func changed(_ fields: [MemoryField]) -> String {
        guard fields.count == 1, let field = fields.first else { return "Changed" }
        return switch field {
        case .text: "Changed"
        case .scope: "Moved"
        case .alwaysKnown: "Always known changed"
        case .sensitive: "Local models only changed"
        case .endDate: "End date changed"
        case .state: "Changed"
        }
    }

    /// A row's tag: the project, or "Everywhere" for a general memory.
    static func scope(_ memory: MemoryRow) -> String {
        guard memory.projectId != nil else { return "Everywhere" }
        // It may only not have come from another device yet.
        return memory.projectName ?? "A project"
    }

    /// "Deleted for good in 29 days".
    static func erasing(at ms: UInt64, now: Date = .now) -> String {
        let days = Int(ceil((Double(ms) / 1000 - now.timeIntervalSince1970) / 86_400))
        return switch days {
        case ...0: "Deleted for good today"
        case 1: "Deleted for good tomorrow"
        default: "Deleted for good in \(days) days"
        }
    }

    /// "2 hours ago", "yesterday".
    static func age(_ ms: UInt64, now: Date = .now) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.dateTimeStyle = .named
        formatter.unitsStyle = .full
        return formatter.localizedString(for: Date(timeIntervalSince1970: Double(ms) / 1000), relativeTo: now)
    }
}
