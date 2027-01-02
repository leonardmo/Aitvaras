import AitvarasCore
import Foundation

/// What a change of a paired device's chat list means for notifications.
/// This Mac's own chats post through the core.
struct ChatNews: Equatable {
    /// Chats that now wait for the user, or ended while nobody looked.
    var news: [ChatSummary] = []
    /// Chats whose earlier notification no longer says anything.
    var settled: Set<String> = []
    /// From the first list since the app started: how things stand, not a change.
    var standing = false

    private static func ended(_ chat: ChatSummary) -> Bool {
        [.finished, .failed, .stopped].contains(chat.state) && chat.unseen
    }

    private static func tells(_ chat: ChatSummary) -> Bool { chat.state == .needsYou || ended(chat) }

    /// What the first list says: a chat that waits still has to say so.
    static func standing(_ chats: [ChatSummary]) -> ChatNews {
        ChatNews(news: chats.filter { $0.state == .needsYou && !$0.archived }, standing: true)
    }

    static func between(_ before: [ChatSummary], _ after: [ChatSummary]) -> ChatNews {
        let earlier = Dictionary(before.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        let news = after.filter { $0.state != earlier[$0.id]?.state && !$0.archived && tells($0) }
        let still = Set(after.filter(tells).map(\.id)).union(news.map(\.id))
        return ChatNews(news: news, settled: Set(earlier.keys).subtracting(still))
    }
}

/// Notifications about chats on paired devices. News waits while the user is
/// active on another device (D41): the core says when it is time. Until then
/// newer news of a chat takes the place of the older, and a settled chat
/// posts nothing.
@MainActor
final class ChatNotices {
    /// What the app knows at the moment something is posted.
    struct Now {
        var notifies: () -> Bool
        var sound: () -> Bool
        var inFront: () -> Bool
        var looksAt: (_ device: String, _ chat: String) -> Bool
    }

    private struct Key: Hashable {
        let device: String, chat: String
    }

    private let now: Now
    /// Returns when it is time to notify about a chat of a device; false: never.
    private let time: (String) async -> Bool
    private let post: (NotificationRequest, SidebarSelection) -> Void
    private let withdraw: ([String]) -> Void
    private var held: [Key: (news: ChatSummary, wait: Task<Void, Never>)] = [:]

    init(
        now: Now, time: @escaping (String) async -> Bool,
        post: @escaping (NotificationRequest, SidebarSelection) -> Void, withdraw: @escaping ([String]) -> Void
    ) {
        (self.now, self.time, self.post, self.withdraw) = (now, time, post, withdraw)
    }

    static func prefix(_ device: String) -> String { "chat-\(device)-" }

    func tell(_ device: String, name: String, _ change: ChatNews) {
        for chat in change.settled { held.removeValue(forKey: Key(device: device, chat: chat))?.wait.cancel() }
        withdraw(change.settled.map { Self.prefix(device) + $0 })
        // Whoever opens the app sees how things stand.
        guard now.notifies(), !(change.standing && now.inFront()) else { return }
        for chat in change.news where !now.looksAt(device, chat.id) { hold(chat, on: device, name: name) }
    }

    /// The device is no longer paired.
    func forget(_ device: String) {
        for (key, one) in held where key.device == device {
            one.wait.cancel()
            held[key] = nil
        }
    }

    private func hold(_ chat: ChatSummary, on device: String, name: String) {
        let key = Key(device: device, chat: chat.id)
        // It waits since the first news, or a busy chat would put it off for good.
        if held[key] != nil {
            held[key]?.news = chat
            return
        }
        held[key] = (chat, Task { [weak self, time] in
            let isTime = await time(device)
            guard !Task.isCancelled, let self, let news = held.removeValue(forKey: key)?.news else { return }
            // Much can have changed while it waited.
            guard isTime, now.notifies(), !now.looksAt(device, chat.id) else { return }
            post(Self.request(news, on: device, name: name, silent: !now.sound()), .chat(chat.id, on: .device(device)))
        })
    }

    static func request(_ chat: ChatSummary, on device: String, name: String, silent: Bool) -> NotificationRequest {
        let what = switch chat.state {
        case .needsYou: "Needs you on"
        case .failed: "Failed on"
        case .stopped: "Stopped on"
        default: "Finished on"
        }
        return NotificationRequest(
            id: prefix(device) + chat.id, title: chat.title, body: "\(what) \(name)",
            needsYou: chat.state == .needsYou, chat: chat.id, silent: silent)
    }
}

/// Where a pressed notification leads: written into it, read from it.
enum NoticeTarget {
    static func info(_ target: SidebarSelection) -> [String: String] {
        switch target {
        case .chat(let id, let place): ["chat": id].merging(place.deviceId.map { ["device": $0] } ?? [:]) { $1 }
        case .devices: ["page": "devices"]
        case .activity: ["page": "activity"]
        default: [:]
        }
    }

    static func read(_ info: [AnyHashable: Any]) -> SidebarSelection? {
        if let chat = info["chat"] as? String {
            return .chat(chat, on: (info["device"] as? String).map(Place.device) ?? .mac)
        }
        return switch info["page"] as? String {
        case "devices": .devices
        case "activity": .activity
        default: nil
        }
    }

    /// Of what the core posts: this Mac's chats, messages that couldn't be
    /// delivered, and its devices' news.
    static func of(_ notification: NotificationRequest) -> SidebarSelection? {
        if let chat = notification.chat { return .chat(chat, on: .mac) }
        if notification.id.hasPrefix("undelivered-") { return .activity }
        return notification.id.hasPrefix("device-") ? .devices : nil
    }
}

extension AppSession {
    /// Opens what a pressed notification is about, as soon as its device and
    /// chat are here: the press may have started the app.
    func open(notice target: SidebarSelection?) {
        opening = target
        followNotice()
    }

    func followNotice() {
        guard let target = opening else { return }
        switch target {
        case .chat(let id, let place):
            let list = place.deviceId.map { device($0)?.chats } ?? chats
            if summary(of: id, on: place) == nil, list?.hasLoaded != true { return }
            opening = nil
            // It can have moved to another device since.
            if summary(of: id, on: place) != nil {
                select(target)
            } else if let now = find(chat: id)?.selection {
                select(now)
            }
        default:
            opening = nil
            select(target)
        }
    }
}
