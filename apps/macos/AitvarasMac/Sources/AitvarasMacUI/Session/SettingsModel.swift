import AitvarasCore
import AppKit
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
    /// A device that asks to use this Mac (`on` is nil) or a paired one.
    case accessAsk(on: String?, by: String)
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
    /// The browser sign-ins of hosted servers on this Mac, by server.
    public private(set) var signIns: [String: McpSignIn] = [:]
    /// Servers whose sign-in ended, until they are signed in to again.
    private var ended: Set<String> = []
    /// Not Now on a chat's "Sign in again" card.
    private var putOff: Set<String> = []
    /// What connecting a server from Settings came to.
    private(set) var connections: [String: McpConnection] = [:]
    private(set) var connecting: Set<String> = []
    /// Why the last sign-in or connection attempt didn't start.
    private(set) var serverProblems: [String: String] = [:]
    /// The page shown.
    public var location: SettingsLocation = .chats
    /// The setting a search result jumped to, for a moment.
    public var highlighted: String?

    @ObservationIgnored private var attempts: [String: Int] = [:]
    @ObservationIgnored private let core: AitvarasCore
    /// Says what went wrong (the session's error banner).
    @ObservationIgnored var report: @MainActor (Error) -> Void = { _ in }
    /// The update settings (check automatically, keep this version, update
    /// on its own), sent
    /// to the updater whenever the core's values arrive.
    @ObservationIgnored var applyUpdates: @MainActor (Bool, Bool, Bool) -> Void = { _, _, _ in }
    /// The models this Mac has for an agent's explanations, by its name.
    @ObservationIgnored var explainModels: @MainActor (String) -> [(id: String, name: String)] = { _ in [] }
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
        subscriptions.append(core.subscribeMcpSignIns(listener: SignInFeed { [weak self] in
            self?.show($0)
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

    /// A switch; one that can't be read counts as on, as in the core.
    func isOn(_ id: String) -> Bool {
        row(id).flatMap { SettingJSON.bool($0.valueJson) } ?? true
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

    /// Throws what is wrong with the command, for the popup to show.
    func allowCommand(_ command: String, in project: String) async throws {
        try await core.allowCommand(projectId: project, command: command)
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

    // MARK: Hosted servers

    func show(_ all: [McpSignIn]) {
        signIns = Dictionary(all.map { ($0.serverId, $0) }, uniquingKeysWith: { _, last in last })
        for signIn in all {
            switch signIn.status {
            // `needed` too: after a restart, or on a Mac that never had one,
            // nothing says that it ended, but the tools don't work either.
            case .again, .needed:
                ended.insert(signIn.serverId)
            case .signedIn:
                ended.remove(signIn.serverId)
                putOff.remove(signIn.serverId)
                // Settings asked for it: say what it came to.
                if connections[signIn.serverId] == .signIn { connect(signIn.serverId) }
            case .waiting, .failed:
                break
            }
        }
        ended.formIntersection(signIns.keys)
    }

    /// The servers on in `project` whose sign-in ended or is missing here.
    func endedSignIns(in project: String) -> [McpServerRow] {
        mcpServers.rows.filter { server in
            ended.contains(server.id) && !putOff.contains(server.id)
                && server.projects.contains { $0.projectId == project && $0.on }
        }
    }

    func putOffSignIn(_ server: String) {
        cancelSignIn(server)
        putOff.insert(server)
    }

    func signIn(_ server: String) async throws {
        try await core.signInToMcpServer(serverId: server)
    }

    func cancelSignIn(_ server: String) {
        try? core.cancelMcpSignIn(serverId: server)
    }

    /// Opens a sign-in page the core checked. Only ever on a click.
    func openSignIn(_ page: String) {
        guard let url = URL(string: page), Self.mayOpen(url) else { return }
        NSWorkspace.shared.open(url)
    }

    /// A web page over HTTPS, or one on this Mac.
    static func mayOpen(_ url: URL) -> Bool {
        url.scheme == "https" || (url.scheme == "http" && ["127.0.0.1", "[::1]", "::1", "localhost"].contains(url.host()))
    }

    func signOut(_ server: String) {
        // They know: no card in the chats.
        putOff.insert(server)
        connections[server] = nil
        attempt(server) { [core] in
            try await core.signOutOfMcpServer(serverId: server)
            return nil
        }
    }

    /// Tries a server; one that wants a browser sign-in gets one.
    /// `again`: its address or key changed, so an attempt still under way
    /// says nothing about it.
    func connect(_ server: String, again: Bool = false) {
        attempt(server, again: again) { [core] in try await core.connectMcpServer(serverId: server) }
    }

    func enterKey(_ key: String, for server: String) {
        attempt(server) { [core] in
            try await core.setMcpServerKey(serverId: server, key: key)
            return try await core.connectMcpServer(serverId: server)
        }
    }

    /// One attempt per server; only the latest one's result counts.
    func attempt(
        _ server: String, again: Bool = false, _ work: @escaping @MainActor () async throws -> McpConnection?
    ) {
        guard connecting.insert(server).inserted || again else { return }
        serverProblems[server] = nil
        let number = (attempts[server] ?? 0) + 1
        attempts[server] = number
        Task {
            var connection: McpConnection?
            var problem: String?
            do { connection = try await work() } catch { problem = AppSession.describe(error) }
            guard attempts[server] == number else { return }
            connecting.remove(server)
            if let connection { connections[server] = connection }
            serverProblems[server] = problem
        }
    }

    /// Adds a hosted server, on in one project or in all, and connects it.
    func addServer(name: String, address: String, project: String?) async throws -> String {
        let server = try await core.addMcpServer(input: McpServerInput(
            name: name, kind: .http, target: address, args: [], settings: [], runsLocallyOnly: false,
            allProjects: project == nil))
        if let project { try await core.setMcpServerOn(serverId: server, projectId: project, on: true) }
        connect(server)
        return server
    }

    /// Its tools: those it listed when this Mac last connected, else those
    /// the user marked. A mark set since then is in the row first.
    func tools(of server: McpServerRow) -> [McpToolRow] {
        guard case .connected(let listed) = connections[server.id] else { return server.marks }
        let marks = Dictionary(server.marks.map { ($0.tool, $0) }, uniquingKeysWith: { _, last in last })
        return listed.map { tool in
            if let mark = marks[tool.tool], mark.definition == tool.definition { mark } else { tool }
        }
    }

    /// For tests, whose servers don't answer.
    func show(connected tools: [McpToolRow], to server: String) {
        connections[server] = .connected(tools: tools)
    }

    func mark(_ tool: McpToolRow, as mark: ToolMarkKind, of server: McpServerRow) {
        Task {
            do {
                try await core.setMcpToolMark(
                    serverId: server.id, tool: tool.tool, mark: mark, definition: tool.definition)
            } catch { report(error) }
        }
    }

    /// Returns the server's ID: a new one for another host.
    func changeAddress(of server: McpServerRow, to address: String) async throws -> String {
        let id = try await core.setMcpServerAddress(serverId: server.id, address: address)
        connections[server.id] = nil
        serverProblems[server.id] = nil
        connect(id, again: true)
        return id
    }

    /// A web server nobody gave a key yet, unless this Mac knows that it has
    /// a sign-in in the browser.
    func takesFirstKey(_ server: McpServerRow) -> Bool {
        guard server.kind == .http, server.secretSettings.isEmpty, !server.unencrypted else { return false }
        switch signIns[server.id]?.status {
        case .needed, .again, .waiting, .signedIn: return false
        case .failed, nil: return true
        }
    }

    /// A new value for the secret `name`, or without one the server's first
    /// key. On this Mac, or on the device `place`, which then tries the server
    /// by itself. One that is gone from `devices` gets nothing, and nor does
    /// this Mac instead.
    func replaceSecret(
        _ name: String?, of server: McpServerRow, with value: String, on place: String? = nil,
        among devices: [PairedDevice] = []
    ) async throws {
        if let place {
            guard let device = devices.first(where: { $0.id == place }) else {
                throw CoreError.Invalid(message: ServerWords.gone)
            }
            if let name {
                try await device.remote.replaceMcpSecret(serverId: server.id, setting: name, value: value)
            } else {
                try await device.remote.addMcpKey(serverId: server.id, value: value)
            }
            return
        }
        if let name {
            try await core.replaceMcpSecret(serverId: server.id, setting: name, value: value)
        } else {
            try await core.setMcpServerKey(serverId: server.id, key: value)
        }
        if server.kind == .http { connect(server.id, again: true) }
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
    static let name = "device.name"
    static let notifications = "device.notifications"
    static let receiveFiles = "device.files.receive"
    static let appearanceMode = "appearance.mode"
    static let backdrop = "appearance.backdrop"
    static let backdropColors = "appearance.backdropColors"
    static let alwaysAnimate = "appearance.alwaysAnimate"
    static let chatTextSize = "appearance.chatTextSize"
    static let projectAgent = "project.chats.agent"
    static let projectModel = "project.chats.model"
    static let projectEffort = "project.chats.effort"
    static let projectMode = "project.chats.mode"
    /// Followed by the agent's name.
    static let explain = "chats.explain."
    static let projectSetup = "project.setup.command"
    static let reviewAgent = "project.review.agent"
    static let reviewModel = "project.review.model"
    static let reviewEffort = "project.review.effort"
    static let reviewAlways = "project.review.always"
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

/// Hands the core's sign-ins to the main actor, in order.
private final class SignInFeed: McpSignInsListener {
    private let stream: AsyncStream<[McpSignIn]>.Continuation

    init(_ apply: @escaping @MainActor ([McpSignIn]) -> Void) {
        let (values, stream) = AsyncStream<[McpSignIn]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        Task { @MainActor in
            for await signIns in values { apply(signIns) }
        }
    }

    deinit { stream.finish() }

    func onSignIns(signIns: [McpSignIn]) { stream.yield(signIns) }
}
