import AitvarasCore
import Foundation
import Observation

/// A subchat of the open chat and the device that runs it.
struct PlacedSubchat: Identifiable {
    let place: Place
    let row: SubchatRow
    /// Why its device can't be reached: the row is the last one it sent.
    var away: String?

    var id: String { row.chat.id }
    var placed: PlacedChat { PlacedChat(place: place, chat: row.chat) }
    var isActive: Bool { row.chat.state == .running || row.chat.state == .needsYou }

    var step: String { [row.step, away ?? ""].filter { !$0.isEmpty }.joined(separator: ", ") }
}

/// The open chat's subchats on every device in reach (chat.md, "Subchats"),
/// or every chat that waits for the user.
@MainActor
@Observable
final class Subchats {
    /// `nil`: the chats of any parent, and of none, with a card for the user.
    let parent: String?
    private var lists: [Place: KeyedList<SubchatsPatch>] = [:]
    @ObservationIgnored private var subscriptions: [Place: ScreenSubscription] = [:]
    @ObservationIgnored private var closed = false

    init(parent: String?) { self.parent = parent }

    /// The subchats by device, the most urgent first.
    func rows(on place: Place) -> [SubchatRow] { lists[place]?.rows ?? [] }

    var places: [Place] { Array(lists.keys) }

    /// Follows these devices and no others.
    func follow(_ targets: [(place: Place, target: ChatTarget)]) throws {
        guard !closed else { return }
        for place in Set(lists.keys).subtracting(targets.map(\.place)) {
            lists[place] = nil
            if let old = subscriptions.removeValue(forKey: place) { Task { await old.close() } }
        }
        for (place, target) in targets where lists[place] == nil {
            let list = KeyedList<SubchatsPatch>()
            let feed = PatchFeed<SubchatsPatch> { [weak list] in list?.apply($0) }
            subscriptions[place] = switch (target, parent) {
            case (.mac(let core), let parent?): try core.subscribeSubchats(parentId: parent, listener: feed)
            case (.device(let core), let parent?): core.subscribeSubchats(parentId: parent, listener: feed)
            case (.mac(let core), nil): core.subscribeWaiting(listener: feed)
            case (.device(let core), nil): core.subscribeWaiting(listener: feed)
            }
            lists[place] = list
        }
    }

    /// No listener call follows once this returns.
    func close() async {
        closed = true
        for subscription in subscriptions.values { await subscription.close() }
        subscriptions = [:]
    }

    /// The most urgent first, also between devices; then in the order they
    /// were started, which their IDs are in. While a subchat moves two devices
    /// may send it: the one in reach counts.
    static func merged(_ rows: [PlacedSubchat]) -> [PlacedSubchat] {
        var seen: Set<String> = []
        return rows.sorted { ($0.away == nil ? 0 : 1, $0.id) < ($1.away == nil ? 0 : 1, $1.id) }
            .filter { seen.insert($0.id).inserted }
            .sorted { ($0.row.urgency, $0.id) < ($1.row.urgency, $1.id) }
    }
}

/// What the strip above the composer says (composer.md, "Subchats").
struct SubchatStripModel {
    static let shownRows = 3

    let subchats: [PlacedSubchat]
    var showsAll = false

    /// "3 subchats, 2 running, 1 needs you".
    var title: String {
        // One that waits for the user counts only as that.
        let needsYou = subchats.count { $0.row.chat.dot == .needsYou }
        let states = subchats.map(\.row.chat).filter { $0.dot != .needsYou }.map(\.state)
        let parts = [
            (states.count { $0 == .running }, "running"), (states.count { $0 == .finished }, "finished"),
            (states.count { $0 == .failed }, "failed"), (needsYou, needsYou == 1 ? "needs you" : "need you"),
        ]
        return ([subchats.count == 1 ? "1 subchat" : "\(subchats.count) subchats"]
            + parts.filter { $0.0 > 0 }.map { "\($0.0) \($0.1)" }).joined(separator: ", ")
    }

    var shown: [PlacedSubchat] { showsAll ? subchats : Array(subchats.prefix(Self.shownRows)) }

    var more: String? {
        let hidden = subchats.count - shown.count
        return hidden > 0 ? "\(hidden) more" : nil
    }

    var canStop: Bool { subchats.contains(where: \.isActive) }
}

/// A chat in the list with its subchats, the oldest first
/// (shell-and-sidebar.md, "Subchats").
struct ChatNode: Identifiable {
    let chat: PlacedChat
    var subchats: [PlacedChat] = []

    var id: String { chat.id }

    /// One of its subchats runs or waits for the user.
    var runs: Bool { subchats.contains { $0.chat.state == .running || $0.chat.dot == .needsYou } }

    /// The chats of one box that aren't archived. A subchat whose parent isn't
    /// among them stands alone. While a chat moves two devices may list it;
    /// its subchats stand under one of its rows, that of their own device
    /// where there is one.
    static func tree(_ chats: [PlacedChat]) -> [ChatNode] {
        let known = Set(chats.map(\.chat.id))
        let tops = chats.filter { placed in
            placed.chat.parent.map { !known.contains($0) || $0 == placed.chat.id } ?? true
        }
        let parents = Dictionary(grouping: tops, by: \.chat.id)
        func parent(_ placed: PlacedChat) -> String? {
            guard let id = placed.chat.parent, id != placed.chat.id, let rows = parents[id] else { return nil }
            return (rows.first { $0.place == placed.place } ?? rows[0]).id
        }
        let children = Dictionary(grouping: chats.filter { parent($0) != nil }) { parent($0) ?? "" }
        return chats.filter { parent($0) == nil }.map { placed in
            ChatNode(chat: placed, subchats: (children[placed.id] ?? []).sorted { $0.chat.id < $1.chat.id })
        }
    }

    /// The rows a box shows: its most recent chats, plus running or waiting
    /// ones and the selected chat, in the list's order. Subchats don't count,
    /// and one that needs its parent's row brings it along.
    static func visible(_ nodes: [ChatNode], showAll: Bool, selected: SidebarSelection?) -> [ChatNode] {
        if showAll { return nodes }
        return nodes.enumerated().filter { index, node in
            index < SidebarView.recentChats || node.chat.chat.state == .running || node.chat.chat.dot == .needsYou
                || node.runs || ([node.chat] + node.subchats).contains { $0.selection == selected }
        }.map(\.element)
    }

    /// What a folded parent shows instead of its own status, when a subchat is
    /// more urgent. The core decides, so every app shows the same.
    func status(away: Set<String> = []) -> ProjectStatus? {
        foldedStatus(
            parent: chat.chat.signal,
            subchats: subchats.filter { !away.contains($0.id) }
                .map { SubchatSignal(title: $0.chat.title, signal: $0.chat.signal) })
    }
}

extension ChatSummary {
    /// Whether it works in the project's own folder, also while it waits for the user.
    func worksInFolder(of project: String) -> Bool {
        projectId == project && worktree == nil && !archived && (state == .running || state == .needsYou)
    }

    var signal: ChatSignal { ChatSignal(state: state, proposalWaits: proposalWaits, stuck: stuck != nil) }
}

/// Which chats the user folded on this Mac: a parent's subchats in the list,
/// and the strip above its composer.
@MainActor
@Observable
final class FoldedChats {
    static let list = "sidebar.foldedChats"
    static let strip = "composer.foldedSubchats"
    /// The oldest choices go, so deleted chats don't pile up.
    static let kept = 200

    private(set) var ids: [String]
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let key: String

    init(_ key: String, defaults: UserDefaults = .standard) {
        self.key = key
        self.defaults = defaults
        ids = defaults.stringArray(forKey: key) ?? []
    }

    func contains(_ chat: String) -> Bool { ids.contains(chat) }

    func toggle(_ chat: String) {
        if let at = ids.firstIndex(of: chat) { ids.remove(at: at) } else { ids.append(chat) }
        ids = ids.suffix(Self.kept)
        defaults.set(ids, forKey: key)
    }
}
