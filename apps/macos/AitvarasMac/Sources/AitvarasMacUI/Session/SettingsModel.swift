import AitvarasCore
import Foundation
import Observation

/// A page of the Settings sidebar (settings-and-empty-states.md).
public enum SettingsLocation: Hashable, Sendable {
    case chats, mcpServers, permissions
    case thisMac, appearance
    /// A paired device's page.
    case device(String)
    /// A device that waits for the user's OK.
    case waitingDevice(String)
    case addDevice
}

/// Settings as the window sees them (#232): the registry's settings with
/// their values, the Always allow grants and the MCP servers, all from the
/// core. Changes go to the core, which passes them through the policy and
/// logs them; the window shows the value once the core sends it back.
@MainActor
@Observable
public final class SettingsModel {
    public let rows = KeyedList<SettingsPatch>()
    public let grants = KeyedList<PermissionsPatch>()
    public let mcpServers = KeyedList<McpServersPatch>()
    /// The page shown.
    public var location: SettingsLocation = .chats
    /// The setting a search result jumped to, for a moment.
    public var highlighted: String?

    @ObservationIgnored private let core: AitvarasCore
    /// Says what went wrong (the session's error banner).
    @ObservationIgnored var report: @MainActor (Error) -> Void = { _ in }
    /// The update settings (check automatically, keep this version, update
    /// on its own), sent
    /// to the updater whenever the core's values arrive.
    @ObservationIgnored var applyUpdates: @MainActor (Bool, Bool, Bool) -> Void = { _, _, _ in }
    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let appearance: Appearance
    /// This Mac's look as kept before it moved into the core, read before
    /// the core's first values can overwrite the copy in `UserDefaults`.
    @ObservationIgnored private var earlier: [(String, String)]?
    /// Changes made in the window, waiting a moment so a drag across the
    /// color picker sends one value, the last.
    @ObservationIgnored private var pending: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var latest: [String: String] = [:]

    init(core: AitvarasCore, defaults: UserDefaults = .standard, appearance: Appearance = .shared) {
        self.core = core
        self.defaults = defaults
        self.appearance = appearance
        earlier = Self.earlierLook(in: defaults)
        do {
            subscriptions.append(try core.subscribeSettings(projectId: nil, listener: PatchFeed<SettingsPatch> { [weak self] in
                guard let self else { return }
                rows.apply($0)
                // The first time, the earlier look goes to the core before
                // the core's defaults reach the window.
                if carryOver() { return }
                applyToApp()
            }))
        } catch {
            report(error)
        }
        subscriptions.append(core.subscribePermissions(listener: PatchFeed<PermissionsPatch> { [weak self] in
            self?.grants.apply($0)
        }))
        subscriptions.append(core.subscribeMcpServers(listener: PatchFeed<McpServersPatch> { [weak self] in
            self?.mcpServers.apply($0)
        }))
        // Only a drag across the color picker waits; the rest goes at once,
        // so quitting right after a change doesn't lose it.
        appearance.onChange = { [weak self] id, json in
            if id == SettingIds.backdropColors { self?.setSoon(id, json) } else { self?.set(id, json) }
        }
    }

    /// The rows on a page, in registry order.
    public func rows(on page: SettingsPage) -> [SettingRow] {
        rows.rows.filter { $0.page == page }
    }

    public func row(_ id: String) -> SettingRow? {
        rows.rows.first { $0.id == id }
    }

    /// Sets a setting to `json` (a JSON value), or resets it with `nil`.
    public func set(_ id: String, _ json: String?, project: String? = nil) {
        Task {
            do {
                try await core.setSetting(settingId: id, projectId: project, valueJson: json)
            } catch {
                report(error)
            }
        }
    }

    /// Like `set`, but only the last of quick changes is sent.
    func setSoon(_ id: String, _ json: String) {
        pending[id]?.cancel()
        latest[id] = json
        pending[id] = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(300))
            guard !Task.isCancelled, let self else { return }
            pending[id] = nil
            latest[id] = nil
            set(id, json)
        }
    }

    /// Sends what is still waiting, at once; for closing.
    func flush() async {
        let waiting = latest
        for task in pending.values { task.cancel() }
        pending = [:]
        latest = [:]
        for (id, json) in waiting {
            try? await core.setSetting(settingId: id, projectId: nil, valueJson: json)
        }
    }

    public func removeGrant(_ grant: GrantRow) {
        Task {
            do { try await core.removeGrant(grantId: grant.id) } catch { report(error) }
        }
    }

    public func setServer(_ server: McpServerRow, on: Bool, in project: String) {
        Task {
            do {
                try await core.setMcpServerOn(serverId: server.id, projectId: project, on: on)
            } catch {
                report(error)
            }
        }
    }

    public func deleteServer(_ server: McpServerRow) {
        Task {
            do { try await core.deleteMcpServer(serverId: server.id) } catch { report(error) }
        }
    }

    public func search(_ query: String) -> [SettingsSearchHit] {
        core.searchSettings(query: query)
    }

    /// Opens the page a search result is on and marks its setting.
    public func open(_ hit: SettingsSearchHit) -> SettingsLocation? {
        let location: SettingsLocation? = switch hit.page {
        case .chats: .chats
        case .mcpServers: .mcpServers
        case .permissions: .permissions
        case .device: .thisMac
        case .appearance: .appearance
        case .addDevice: .addDevice
        // Not in Settings: the project page and the Memory page.
        case .project, .memory: nil
        }
        if let location {
            self.location = location
            highlighted = hit.settingId
        }
        return location
    }

    /// The core's values for this Mac's look, applied to the window.
    private func applyToApp() {
        appearance.applyingFromCore {
            if let mode = string(SettingIds.appearanceMode).flatMap(Appearance.Mode.init) {
                appearance.mode = mode
            }
            if let backdrop = string(SettingIds.backdrop).flatMap(Appearance.Backdrop.init) {
                appearance.backdrop = backdrop
            }
            if let colors = row(SettingIds.backdropColors).flatMap({ SettingJSON.strings($0.valueJson) }),
               colors.count == 2 {
                appearance.customColors = colors
            }
        }
        if let size = string(SettingIds.chatTextSize).flatMap(Double.init) {
            appearance.applyingFromCore { appearance.chatSize = Appearance.clampedChatSize(CGFloat(size)) }
        }
        if let animate = row(SettingIds.alwaysAnimate).flatMap({ SettingJSON.bool($0.valueJson) }) {
            Motion.alwaysAnimate = animate
        }
        // Until the core's values arrive: no checks, nothing kept.
        let check = row(SettingIds.updatesCheck).flatMap { SettingJSON.bool($0.valueJson) } ?? false
        let keep = row(SettingIds.updatesKeepVersion).flatMap { SettingJSON.bool($0.valueJson) } ?? false
        let automatic = row(SettingIds.updatesAutomatic).flatMap { SettingJSON.bool($0.valueJson) } ?? false
        applyUpdates(check, keep, automatic)
    }

    private static let carriedKey = "settings.carriedOverToCore"

    /// The look kept in `UserDefaults` before the core had it, unless it
    /// was carried over already.
    private static func earlierLook(in defaults: UserDefaults) -> [(String, String)]? {
        guard !defaults.bool(forKey: carriedKey) else { return nil }
        let animate = defaults.object(forKey: Motion.alwaysAnimateKey) == nil
            ? nil : SettingJSON.bool(defaults.bool(forKey: Motion.alwaysAnimateKey))
        let found: [(String, String?)] = [
            (SettingIds.appearanceMode, defaults.string(forKey: "appearance.mode").map(SettingJSON.quoted)),
            (SettingIds.backdrop, defaults.string(forKey: "appearance.backdrop").map(SettingJSON.quoted)),
            (SettingIds.backdropColors, defaults.stringArray(forKey: "appearance.backdropColors").map(SettingJSON.array)),
            (SettingIds.alwaysAnimate, animate),
        ]
        return found.compactMap { id, json in json.map { (id, $0) } }
    }

    /// Once, on the first values: sends the earlier look for settings the
    /// core still has at their default. Whether it sent any; the window
    /// then waits for them to come back instead of showing the defaults.
    private func carryOver() -> Bool {
        guard let earlier else { return false }
        self.earlier = nil
        defaults.set(true, forKey: Self.carriedKey)
        var sent = false
        for (id, json) in earlier {
            guard let row = row(id), row.isDefault, row.valueJson != json else { continue }
            set(id, json)
            sent = true
        }
        return sent
    }

    private func string(_ id: String) -> String? {
        row(id).flatMap { SettingJSON.string($0.valueJson) }
    }
}

/// The registry's ids the window uses itself.
enum SettingIds {
    static let appearanceMode = "appearance.mode"
    static let backdrop = "appearance.backdrop"
    static let backdropColors = "appearance.backdropColors"
    static let alwaysAnimate = "appearance.alwaysAnimate"
    static let chatTextSize = "appearance.chatTextSize"
    static let projectAgent = "project.chats.agent"
    static let projectModel = "project.chats.model"
    static let projectEffort = "project.chats.effort"
    static let projectMode = "project.chats.mode"
    static let activityClear = "device.activity.clear"
    static let updatesCheck = "device.updates.check"
    static let updatesAutomatic = "device.updates.automatic"
    static let updatesKeepVersion = "device.updates.keepVersion"
}

/// Setting values are JSON; these read and write the few shapes there are.
enum SettingJSON {
    static func string(_ json: String) -> String? {
        decode(json) as? String
    }

    static func bool(_ json: String) -> Bool? {
        decode(json) as? Bool
    }

    static func strings(_ json: String) -> [String]? {
        decode(json) as? [String]
    }

    static func quoted(_ text: String) -> String {
        encode(text)
    }

    static func array(_ texts: [String]) -> String {
        encode(texts)
    }

    static func bool(_ on: Bool) -> String { on ? "true" : "false" }

    private static func decode(_ json: String) -> Any? {
        guard let data = json.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    }

    private static func encode(_ value: Any) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]),
              let text = String(data: data, encoding: .utf8)
        else { return "null" }
        return text
    }
}
