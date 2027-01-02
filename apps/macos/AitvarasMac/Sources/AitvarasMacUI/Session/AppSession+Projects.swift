import AitvarasCore
import AitvarasTokens
import AppKit
import Foundation
import Observation

/// A project the user is about to create, on the project page.
@MainActor
@Observable
final class ProjectDraft {
    enum MacFolder: Equatable {
        /// `~/Aitvaras/Projects/<name>`, created if missing.
        case standard
        case existing(String)
        case none
    }

    var name = ""
    var instructions = ""
    var macFolder: MacFolder = .standard
    /// A folder per other device; `nil` for the default one there.
    var deviceFolders: [String: String?] = [:]
    /// MCP servers switched here, by id; the others stay as they are for a
    /// new project.
    var servers: [String: Bool] = [:]
    /// `nil` leaves it to what was used last.
    var agent: ModelChoice?
    var mode: ChatMode?
    /// How the files reach other devices, once the user picked it.
    var storage: ProjectStorage?
    var runsOn: NewChatsRunOn = .thisDevice
    var mirrors: ProjectMirrors = .allDevices
    /// Other devices whose chosen folder is a repository.
    var gitFolders: Set<String> = []
    private var macIsGit = false
    var creating = false

    /// Git for a folder that is a repository, until the user picks.
    var files: ProjectStorage { storage ?? (hasRepository ? .git : .linkedFolder) }

    private var hasRepository: Bool {
        if case .existing = macFolder, macIsGit { return true }
        return !gitFolders.isEmpty
    }

    /// The folder on this Mac. Looks once whether it is a repository, away
    /// from the main thread: a network share may take long to answer.
    func chooseMacFolder(_ path: String) async {
        macFolder = .existing(path)
        macIsGit = false
        // A file in a worktree or a submodule.
        let git = (path as NSString).appendingPathComponent(".git")
        let isGit = await Task.detached { FileManager.default.fileExists(atPath: git) }.value
        if macFolder == .existing(path) { macIsGit = isGit }
    }

    /// The folder on another device: `nil` for the default one there.
    func setFolder(_ path: String?, isGit: Bool, on device: String) {
        deviceFolders[device] = .some(path)
        if path != nil, isGit { gitFolders.insert(device) } else { gitFolders.remove(device) }
    }

    /// The device `id` gets no folder, so nothing can be only there.
    func leaveOut(_ id: String?) {
        guard let id else { return }
        deviceFolders[id] = nil
        gitFolders.remove(id)
        if storage == .oneDevice(device: id) { storage = nil }
        if runsOn == .device(device: id) { runsOn = .thisDevice }
    }

    /// The device the project is created on: of those with a folder, one
    /// that can be reached now, else the one listed first.
    func firstDevice(among devices: [String], reachable: [String]) -> String? {
        reachable.first { deviceFolders[$0] != nil } ?? devices.first { deviceFolders[$0] != nil }
    }

    /// A device that is no longer paired gets no folder and no copies.
    func keepOnly(paired: [String], thisMac: String?) {
        for id in deviceFolders.keys where !paired.contains(id) { leaveOut(id) }
        if case .selected(let ids) = mirrors {
            let left = ids.filter { paired.contains($0) || $0 == thisMac }
            // Not on all devices: the user chose fewer.
            if left != ids { mirrors = left.isEmpty ? .off : .selected(devices: left) }
        }
    }

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// What's still missing, or `nil` when it can be created.
    var missing: String? {
        if trimmedName.isEmpty { return "Give it a name first." }
        if macFolder == .none && deviceFolders.isEmpty { return "It needs a folder on at least one device." }
        return nil
    }
}

/// Projects, their folders and their page (projects.md).
extension AppSession {
    /// The project whose page has the setting a search found. Each has its
    /// own; General's page shows them all but the builds, which only a
    /// project with a repository has.
    func project(for hit: SettingsSearchHit) -> ProjectRow? {
        Self.isBuilds(hit)
            ? projects.rows.first { $0.storage == .git } : projects.rows.first(where: \.isGeneral)
    }

    /// Where a hit is; a builds hit names the project it opens.
    func place(of hit: SettingsSearchHit) -> String {
        guard Self.isBuilds(hit), let project = project(for: hit) else { return hit.place }
        return "\(project.name) › Builds"
    }

    private static func isBuilds(_ hit: SettingsSearchHit) -> Bool { hit.settingId == "project.setup.command" }

    /// New Project…: the project page, empty. What was typed before stays.
    func startNewProject() {
        if projectDraft == nil { projectDraft = ProjectDraft() }
        select(.newProject)
    }

    func cancelNewProject() {
        projectDraft = nil
        leavePage()
    }

    /// Creates the project and opens a new chat in it. Its folders on other
    /// devices follow as soon as the project has synced there.
    func create(_ draft: ProjectDraft) async {
        guard draft.missing == nil, !draft.creating else { return }
        draft.creating = true
        defer { draft.creating = false }
        let folder: NewProjectFolder = switch draft.macFolder {
        case .standard: .default
        case .existing(let path): .existing(path: path)
        case .none: .elsewhere
        }
        let id: String
        do {
            id = try await core.createProjectWith(
                project: NewProject(
                    name: draft.trimmedName, instructions: draft.instructions, folder: folder,
                    device: draft.macFolder == .none ? draft.firstDevice(
                        among: devices.map(\.id), reachable: devices.filter(\.takesChats).map(\.id)) : nil)).id
        } catch {
            lastError = Self.describe(error)
            return
        }
        // The project is there from here on: what fails now can be set again
        // on its page.
        let files = draft.files
        var filesSet = false
        do {
            // Before the folders on other devices, which then get the code.
            if files != .linkedFolder { try await core.setProjectStorage(projectId: id, storage: files) }
            filesSet = true
            if draft.runsOn != .thisDevice { try await core.setProjectRunsOn(projectId: id, runsOn: draft.runsOn) }
            if draft.mirrors != .allDevices { try await core.setProjectMirrors(projectId: id, mirrors: draft.mirrors) }
            for server in settings.mcpServers.rows {
                guard let on = draft.servers[server.id], on != server.allProjects else { continue }
                try await core.setMcpServerOn(serverId: server.id, projectId: id, on: on)
            }
            for (setting, value) in Self.startSettings(agent: draft.agent, mode: draft.mode) {
                try await core.setSetting(settingId: setting, projectId: id, valueJson: value)
            }
        } catch {
            lastError = Self.describe(error)
        }
        for (device, path) in draft.deviceFolders {
            setFolderOnceSynced(path, for: id, files: filesSet ? files : nil, on: device)
        }
        for _ in 0..<50 where !projects.rows.contains(where: { $0.id == id }) {
            try? await Task.sleep(for: .milliseconds(20))
        }
        // Gone on to something else meanwhile, the user stays there.
        // So does another project they began.
        guard projectDraft === draft else { return }
        projectDraft = nil
        if selection == .newProject { select(.newChat(project: id)) }
    }

    /// The project's settings for "New chats start with".
    static func startSettings(agent: ModelChoice?, mode: ChatMode?) -> [(String, String)] {
        var out: [(String, String)] = []
        if let agent {
            out.append((SettingIds.projectAgent, SettingJSON.quoted(agent.agent.backend)))
            out.append((SettingIds.projectModel, SettingJSON.quoted(agent.model)))
            out.append((SettingIds.projectEffort, SettingJSON.quoted(agent.effort)))
        }
        if let mode, mode != .fullAccess {
            out.append((SettingIds.projectMode, SettingJSON.quoted(mode == .ask ? "ask" : "auto")))
        }
        return out
    }

    /// `files` has to be there as well: the folder is set up by it.
    private func setFolderOnceSynced(_ path: String?, for project: String, files: ProjectStorage?, on id: String) {
        Task {
            for _ in 0..<150 {
                guard let device = device(id) else { return }
                if device.projects.rows.contains(where: { $0.id == project && (files == nil || $0.storage == files) }) {
                    if let path {
                        setFolder(path, for: project, on: .device(id))
                    } else {
                        createDefaultFolder(for: project, on: device)
                    }
                    return
                }
                try? await Task.sleep(for: .milliseconds(200))
            }
            lastError = "\(name(of: .device(id))) hasn't got the project yet. Choose its folder there on the project's page."
        }
    }

    /// No device has a folder for the project that a chat could work in.
    /// General has its own.
    func needsFolder(_ project: String) -> Bool {
        guard let row = projects.rows.first(where: { $0.id == project }), !row.isGeneral else { return false }
        if case .oneDevice(let id) = row.storage {
            let place = place(ofDevice: id)
            guard let other = place.deviceId else { return row.folder == nil }
            return device(other)?.takesChats == true && device(other)?.folder(for: project) == nil
        }
        return row.folder == nil && !devices.contains { $0.folder(for: project) != nil }
    }

    /// Where a new chat could run once the project had a folder there.
    func placesWithoutFolder(for project: String?) -> [Place] {
        guard let row = projects.rows.first(where: { $0.id == project ?? generalProjectId }) else { return [] }
        if case .oneDevice = row.storage { return [] }
        let offered = places(for: row.id)
        let all: [Place] = [.mac] + devices.filter(\.takesChats).map { .device($0.id) }
        return all.filter { !offered.contains($0) }
    }

    /// The folder step: the system's panel here, the folder picker for
    /// another device.
    func chooseFolder(for project: String, on place: Place) {
        guard let row = projects.rows.first(where: { $0.id == project }) else { return }
        switch place {
        case .mac:
            FolderPanel.pick("Agents in \(row.name) work in this folder.") { [weak self] in
                self?.setFolder($0, for: project, on: .mac)
            }
        case .device(let id):
            guard let device = device(id) else { return }
            pickingFolder = folderRequest(for: row, on: device)
        }
    }

    func folderRequest(for project: ProjectRow, on device: PairedDevice) -> FolderRequest {
        FolderRequest(name: project.name, device: device, start: device.folder(for: project.id)) { [weak self] path, _ in
            if let path {
                self?.setFolder(path, for: project.id, on: .device(device.id))
            } else {
                self?.createDefaultFolder(for: project.id, on: device)
            }
        }
    }

    /// `~/Aitvaras/Projects/<name>` on this Mac, created if missing.
    func createDefaultFolder(for project: ProjectRow) {
        let id = project.id
        let name = project.name
        perform { core in
            let path = try await core.defaultProjectFolder(name: name)
            try FileManager.default.createDirectory(atPath: path, withIntermediateDirectories: true)
            try await core.setProjectFolder(projectId: id, folder: path)
        }
    }

    /// Gets the project's code into its folder there, or looks again.
    func setUp(_ project: String, on place: Place) {
        guard let target = target(place) else { return }
        run(target) { try await $0.setUp(project: project) }
    }

    func rename(_ project: String, to name: String) {
        perform { try await $0.renameProject(projectId: project, name: name) }
    }

    /// Puts a project in the place of another, on every device.
    func moveProject(_ project: String, to target: String) {
        perform { try await $0.moveProject(projectId: project, target: target) }
    }

    /// On every device; `nil` lets Aitvaras pick.
    func setIcon(_ icon: AitvarasGlyph?, for project: String) {
        perform { try await $0.setProjectGlyph(projectId: project, glyph: icon?.rawValue) }
    }

    func setInstructions(_ text: String, for project: String) {
        perform { try await $0.setProjectInstructions(projectId: project, instructions: text) }
    }

    /// Deletes the packages builds in it downloaded on this Mac.
    /// Lets chats of `project` read the files of `reads`, or no longer.
    func link(_ project: String, reads: String, linked: Bool) {
        perform { try await $0.setProjectLink(projectId: project, reads: reads, linked: linked) }
    }
}

/// The system's panel for a folder on this Mac.
@MainActor
enum FolderPanel {
    static func pick(_ message: String, _ choose: @escaping @MainActor (String) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = true
        panel.prompt = "Choose"
        panel.message = message
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            MainActor.assumeIsolated { choose(url.path) }
        }
    }
}

/// A folder to pick on a paired device; `nil` is the default one there.
struct FolderRequest: Identifiable {
    /// The project's name.
    let name: String
    let device: PairedDevice
    var start: String?
    /// The folder, `nil` for the default one, and whether it is a repository.
    let choose: @MainActor (String?, Bool) -> Void
    var id: String { "\(device.id)/\(name)" }
}

/// One project's own settings ("New chats start with"), while its page is
/// open.
@MainActor
@Observable
final class ProjectSettings {
    let rows = KeyedList<SettingsPatch>()
    @ObservationIgnored private var subscription: ScreenSubscription?

    init(project: String, core: AitvarasCore) {
        subscription = try? core.subscribeSettings(projectId: project, listener: PatchFeed<SettingsPatch> { [weak self] in
            self?.rows.apply($0)
        })
    }

    func close() {
        let open = subscription
        subscription = nil
        Task { await open?.close() }
    }

    private func value(_ id: String) -> SettingRow? {
        rows.rows.first { $0.id == id && !$0.isDefault }
    }

    /// What the user fixed for the project; `nil` follows the last choice.
    var agent: ModelChoice? { choice(SettingIds.projectAgent, SettingIds.projectModel, SettingIds.projectEffort) }

    /// Who reviews the project's changes; `nil` is the chat's own model.
    var reviewer: ModelChoice? { choice(SettingIds.reviewAgent, SettingIds.reviewModel, SettingIds.reviewEffort) }

    /// "Always review changes", which has a row when off too.
    var reviewsAlways: SettingRow? { rows.rows.first { $0.id == SettingIds.reviewAlways } }

    private func choice(_ agent: String, _ model: String, _ effort: String) -> ModelChoice? {
        guard let agent = value(agent).flatMap({ SettingJSON.string($0.valueJson) }) else { return nil }
        return ModelChoice(
            agent: ChatAgent(kind: agent), model: value(model).flatMap { SettingJSON.string($0.valueJson) } ?? "",
            effort: value(effort).flatMap { SettingJSON.string($0.valueJson) } ?? "")
    }

    /// The command that sets up each new worktree; it has a row when empty too.
    var setup: SettingRow? { rows.rows.first { $0.id == SettingIds.projectSetup } }

    var mode: ChatMode? {
        value(SettingIds.projectMode).flatMap { SettingJSON.string($0.valueJson) }.map { $0 == "ask" ? .ask : .auto }
    }
}
