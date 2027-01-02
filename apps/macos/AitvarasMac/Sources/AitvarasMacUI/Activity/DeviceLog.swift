import AitvarasCore
import Foundation

/// The activity log of another device, while the Activity page shows it
/// (pages.md, "Activity"). Each device keeps its own (D8).
@MainActor
final class DeviceLog {
    let device: PairedDevice
    let list: ActivityListController
    private var subscription: WindowScreenSubscription?

    init(device: PairedDevice) {
        self.device = device
        var requestWindow: (WindowRequest) -> Void = { _ in }
        list = ActivityListController { requestWindow($0) }
        let feed = PatchFeed<ActivityPatch> { [weak list] in list?.apply($0) }
        let subscription = device.remote.subscribeActivity(
            window: .tail(rows: ActivityListController.tailRows), listener: feed)
        self.subscription = subscription
        requestWindow = { [weak subscription] in subscription?.setWindow(window: $0) }
    }

    /// No listener call follows once this returns.
    func close() async {
        await subscription?.close()
        subscription = nil
    }
}

extension PairedDevice {
    /// It runs chats, so it has a log of what they did. A phone only ever
    /// uses others, and never sends a page of its own.
    var hasLog: Bool { details != nil || row.hasScreen == false }

    /// Why its log can't be shown now, if so.
    var logNote: String? {
        awayNote?.asSentence ?? (needsUpdateForUpkeep ? "\(name) needs an update to show its log here." : nil)
    }

    /// Its version is from before its log, build caches and allowed commands
    /// could be reached from here.
    var needsUpdateForUpkeep: Bool { details?.showsActivity == false }

    /// Its page has "Clear entries older than", also while it is away.
    var logCanBeCleared: Bool { details?.mayUse == true && details?.showsActivity == true }

    /// Its log, build caches and allowed commands can be reached now.
    var takesUpkeep: Bool { takesChats && details?.showsActivity == true }
}

extension AppSession {
    /// The devices whose log the Activity page offers beside this Mac's.
    var devicesWithLog: [PairedDevice] { devices.filter(\.hasLog) }

    /// Shows the log of the device `id`, or with `nil` only this Mac's.
    func showLog(of id: String?) {
        let next = id.flatMap(device)
        guard deviceLog?.device !== next else { return }
        let old = deviceLog
        deviceLog = next.map { device in
            let log = DeviceLog(device: device)
            log.list.explain = { [weak self] in self?.explanation(of: $0, on: .device(device.id)) }
            return log
        }
        if let old { Task { await old.close() } }
    }

    /// Where a command for chats on Pi can be allowed for `project`: the
    /// devices in reach that have a folder for it. General always has one.
    func placesForCommands(in project: String) -> [Place] {
        let others = devices.filter { device in
            device.takesUpkeep
                && device.projects.rows.contains { $0.id == project && ($0.isGeneral || $0.folder != nil) }
        }
        let here = projects.rows.contains { $0.id == project && ($0.isGeneral || $0.folder != nil) }
        return (here ? [.mac] : []) + others.map { .device($0.id) }
    }

    /// Throws what is wrong with the command, for the popup to show.
    func allowCommand(_ command: String, in project: String, on place: Place) async throws {
        switch place {
        case .mac: try await settings.allowCommand(command, in: project)
        case .device(let id): try await reached(id).remote.allowCommand(projectId: project, command: command)
        }
    }

    /// The size of the packages agents' builds downloaded in `project`.
    func cacheSize(of project: String, on place: Place) async throws -> UInt64 {
        switch place {
        case .mac: try await core.projectCacheSize(projectId: project)
        case .device(let id): try await reached(id).remote.projectCacheSize(projectId: project)
        }
    }

    func clearCaches(of project: String, on place: Place) async {
        do {
            switch place {
            case .mac: try await core.clearProjectCaches(projectId: project)
            case .device(let id): try await reached(id).remote.clearProjectCaches(projectId: project)
            }
        } catch {
            lastError = Self.describe(error)
        }
    }

    func clearing(on place: Place) -> ActivityClearing {
        if let known = clearings[place] { return known }
        let new = ActivityClearing(session: self, place: place)
        clearings[place] = new
        return new
    }

    func answerClearing(_ card: String, on place: Place, approved: Bool) async throws {
        switch (place, approved) {
        case (.mac, true): try await core.approve(cardId: card, forProject: false)
        case (.mac, false): try await core.deny(cardId: card, reason: nil)
        case (.device(let id), true): try await reached(id).remote.approve(cardId: card, forProject: false)
        case (.device(let id), false): try await reached(id).remote.deny(cardId: card, reason: nil)
        }
    }

    /// It may have been unpaired since the user chose it.
    func reached(_ id: String) throws -> PairedDevice {
        guard let device = device(id) else {
            throw CoreError.NotFound(message: "That device is no longer paired.")
        }
        return device
    }
}
