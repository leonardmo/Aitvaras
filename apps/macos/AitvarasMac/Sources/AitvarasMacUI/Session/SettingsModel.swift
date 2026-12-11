import AitvarasCore
import Foundation
import Observation

/// A page of the Settings sidebar (settings-and-empty-states.md).
public enum SettingsLocation: Hashable, Sendable {
    case chats, mcpServers, permissions
    case thisMac, appearance
    /// A paired device's page.
    case device(String)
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
    @ObservationIgnored private var subscriptions: [ScreenSubscription] = []
    @ObservationIgnored private let defaults: UserDefaults

    init(core: AitvarasCore, defaults: UserDefaults = .standard) {
        self.core = core
        self.defaults = defaults
        do {
            subscriptions.append(try core.subscribeSettings(projectId: nil, listener: PatchFeed<SettingsPatch> { [weak self] in
                guard let self else { return }
                let first = !rows.hasLoaded
                rows.apply($0)
                applyToApp()
                if first { carryOverFromDefaults() }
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
        Appearance.shared.onChange = { [weak self] id, json in self?.set(id, json) }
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
        let appearance = Appearance.shared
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
        if let animate = row(SettingIds.alwaysAnimate).flatMap({ SettingJSON.bool($0.valueJson) }) {
            Motion.alwaysAnimate = animate
        }
    }

    /// Once: this Mac's look as it was kept before it moved into the core.
    private func carryOverFromDefaults() {
        let key = "settings.carriedOverToCore"
        guard !defaults.bool(forKey: key) else { return }
        defaults.set(true, forKey: key)
        let carried: [(String, String?)] = [
            (SettingIds.appearanceMode, defaults.string(forKey: "appearance.mode").map(SettingJSON.quoted)),
            (SettingIds.backdrop, defaults.string(forKey: "appearance.backdrop").map(SettingJSON.quoted)),
            (SettingIds.backdropColors, defaults.stringArray(forKey: "appearance.backdropColors").map(SettingJSON.array)),
            (SettingIds.alwaysAnimate, defaults.object(forKey: Motion.alwaysAnimateKey) == nil
                ? nil : (defaults.bool(forKey: Motion.alwaysAnimateKey) ? "true" : "false")),
        ]
        for (id, json) in carried {
            guard let json, let row = row(id), row.isDefault, row.valueJson != json else { continue }
            set(id, json)
        }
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
    static let activityClear = "device.activity.clear"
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
