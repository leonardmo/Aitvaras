import AitvarasCore
import Foundation

/// The open chat's subchats, and what the user does with them.
extension AppSession {
    /// Each device in reach has its own part of them, and of the chats that
    /// wait for the user.
    func followSubchats() {
        let places: [Place] = [.mac] + devices.map { .device($0.id) }
        let targets = places.compactMap { place in target(place).map { (place, $0) } }
        do {
            try waiting.chats.follow(targets)
            try subchats?.follow(targets)
        } catch {
            lastError = Self.describe(error)
        }
    }

    /// The open chat's subchats, the most urgent first.
    var openSubchats: [PlacedSubchat] {
        guard let subchats else { return [] }
        return Subchats.merged(subchats.places.flatMap { place in
            subchats.rows(on: place).map { row in
                PlacedSubchat(place: place, row: row, away: awayNote(place))
            }
        })
    }

    /// "Home server is offline".
    private func awayNote(_ place: Place) -> String? {
        guard let device = place.deviceId.flatMap({ device($0) }) else { return nil }
        return switch device.reach {
        case .current: nil
        case .offline: "\(device.name) is offline"
        case .notAllowed: "\(device.name) doesn't allow this Mac"
        }
    }

    func isAway(_ place: Place) -> Bool {
        place.deviceId.map { device($0)?.isCurrent != true } ?? false
    }

    /// Whether the open subchats' cards may show: a device that took its
    /// permission back can't be answered.
    func mayAnswer(on place: Place) -> Bool {
        place.deviceId.map { device($0)?.isBlocked == false } ?? true
    }

    /// Where a chat known only by its ID is: live on some device, else its
    /// copy.
    func find(chat id: String) -> (selection: SidebarSelection, chat: ChatSummary)? {
        for place in [.mac] + devices.filter(\.isCurrent).map({ Place.device($0.id) }) {
            if let live = summary(of: id, on: place) { return (.chat(id, on: place), live) }
        }
        if let copy = mirror(id) { return (.mirror(id), copy.chat) }
        for device in devices {
            if let last = summary(of: id, on: .device(device.id)) { return (.chat(id, on: .device(device.id)), last) }
        }
        return nil
    }

    /// A model of a start card by its name, where its device has told it.
    func modelName(of choice: WorkerChoice) -> String? {
        let place: Place = choice.device == "local" ? .mac : place(ofDevice: choice.device)
        if choice.agent == .pi {
            return localModel(choice: choice.model, servers: modelServers(on: place)).name
        }
        return agentModels(on: place)[choice.agent]?.first { $0.id == choice.model }?.name
    }

    func openChat(id: String) {
        guard let found = find(chat: id) else {
            lastError = "That chat isn't on this Mac, and its device can't be reached."
            return
        }
        select(found.selection)
    }

    func newSubchat(of chat: PlacedChat) {
        select(.newSubchat(of: chat.chat.id, on: chat.place))
    }

    /// Stops the chat and all of its subchats, and says which devices it
    /// couldn't reach.
    func stopAll(_ chat: String, on place: Place) {
        guard let target = target(place) else { return }
        Task {
            do {
                let missed = try await target.stopAll(chat: chat)
                if let problem = Self.notStopped(missed) { lastError = problem }
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    static func notStopped(_ devices: [String]) -> String? {
        guard !devices.isEmpty else { return nil }
        return "Couldn't reach \(devices.formatted(.list(type: .and).locale(Locale(identifier: "en_US")))). "
            + "Subchats there may still run."
    }

    /// The ✕ on a finished subchat's row.
    func markSeen(_ subchat: PlacedSubchat) {
        guard let target = target(subchat.place) else { return }
        let id = subchat.id
        run(target) { try await $0.markSeen(chat: id) }
    }

    /// The chat a new subchat is written for, and where.
    var newSubchatParent: (chat: ChatSummary, place: Place)? {
        guard case .newSubchat(let parent, let place) = selection else { return nil }
        return summary(of: parent, on: place).map { ($0, place) }
    }

    /// The model a new subchat starts with, unless the user picks another.
    static func subchatChoice(of parent: ChatSummary) -> ModelChoice {
        ModelChoice(
            agent: parent.agent ?? .claudeCode, model: parent.model, effort: parent.effort, account: parent.account)
    }

    /// What a subchat of a chat on a local model runs on. A copy doesn't say
    /// which model that is; the device's own row, `lastKnown`, does.
    static func localChoice(of parent: ChatSummary, lastKnown: ChatSummary?) -> ModelChoice {
        subchatChoice(of: lastKnown.flatMap { $0.agent == .pi ? $0 : nil } ?? parent)
    }

    /// The mode it starts in: the `picked` one if its parent still allows it,
    /// else its parent's, though never Full access.
    static func subchatMode(of parent: ChatSummary, agent: ChatAgent, picked: ChatMode? = nil) -> ChatMode {
        if let picked, picked == .ask || picked == .auto && parent.mode != .ask { return picked }
        guard parent.mode == .fullAccess else { return parent.mode }
        // No reviewer reads along on a local model.
        return agent == .pi ? .ask : .auto
    }
}
