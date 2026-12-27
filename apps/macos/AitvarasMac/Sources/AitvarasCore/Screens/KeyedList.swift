import Observation

/// The edits every keyed screen sends (projects, approval cards, later
/// chats and more): the whole list, then index edits applied in order.
public enum ListEdit<Row: Sendable>: Sendable {
    case reset([Row])
    case insert(Int, Row)
    case remove(Int)
    case update(Int, Row)
}

/// A screen's patch type, seen as a generic list edit. A new keyed screen
/// needs only this conformance on the Swift side.
public protocol KeyedListPatch: Sendable {
    associatedtype Row: Sendable
    var edit: ListEdit<Row> { get }
}

extension ProjectsPatch: KeyedListPatch {
    public var edit: ListEdit<ProjectRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}

extension ApprovalsPatch: KeyedListPatch {
    public var edit: ListEdit<ApprovalCardView> {
        switch self {
        case .reset(let cards): .reset(cards)
        case .insert(let index, let card): .insert(Int(index), card)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let card): .update(Int(index), card)
        }
    }
}

/// The app's copy of a keyed screen. SwiftUI views observe `rows`; a batch
/// is applied as one change, so a view updates once per batch.
@MainActor
@Observable
public final class KeyedList<Patch: KeyedListPatch> {
    public private(set) var rows: [Patch.Row] = []
    /// False until the first batch (the core always starts with a reset).
    public private(set) var hasLoaded = false
    /// Set when a patch didn't fit the list. That is a core bug; the list
    /// keeps what it has and the next reset repairs it.
    public private(set) var outOfSync = false

    public init() {}

    public func apply(_ patches: [Patch]) {
        var next = rows
        for patch in patches {
            switch patch.edit {
            case .reset(let all):
                next = all
                outOfSync = false
            case .insert(let index, let row):
                guard index >= 0, index <= next.count else { outOfSync = true; continue }
                next.insert(row, at: index)
            case .remove(let index):
                guard next.indices.contains(index) else { outOfSync = true; continue }
                next.remove(at: index)
            case .update(let index, let row):
                guard next.indices.contains(index) else { outOfSync = true; continue }
                next[index] = row
            }
        }
        rows = next
        hasLoaded = true
    }
}

extension ChatsPatch: KeyedListPatch {
    public var edit: ListEdit<ChatSummary> {
        switch self {
        case .reset(let chats): .reset(chats)
        case .insert(let index, let chat): .insert(Int(index), chat)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let chat): .update(Int(index), chat)
        }
    }
}

extension MirrorsPatch: KeyedListPatch {
    public var edit: ListEdit<MirroredChat> {
        switch self {
        case .reset(let chats): .reset(chats)
        case .insert(let index, let chat): .insert(Int(index), chat)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let chat): .update(Int(index), chat)
        }
    }
}

extension SettingsPatch: KeyedListPatch {
    public var edit: ListEdit<SettingRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}

extension PermissionsPatch: KeyedListPatch {
    public var edit: ListEdit<GrantRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}

extension McpServersPatch: KeyedListPatch {
    public var edit: ListEdit<McpServerRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}

extension MemoryPatch: KeyedListPatch {
    public var edit: ListEdit<MemoryPageRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}

extension SubchatsPatch: KeyedListPatch {
    public var edit: ListEdit<SubchatRow> {
        switch self {
        case .reset(let rows): .reset(rows)
        case .insert(let index, let row): .insert(Int(index), row)
        case .remove(let index): .remove(Int(index))
        case .update(let index, let row): .update(Int(index), row)
        }
    }
}
