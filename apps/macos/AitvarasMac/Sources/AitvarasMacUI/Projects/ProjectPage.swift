import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The project page (projects.md, "One home for project settings"): the
/// same groups for a project that is being created and for its settings
/// afterwards. A new one is kept in the draft until Create Project; an
/// existing one changes at once, on every device.
struct ProjectPage: View {
    let session: AppSession
    let content: Content

    enum Content {
        case new(ProjectDraft)
        case existing(ProjectRow)
    }

    var body: some View {
        VStack(spacing: 0) {
            switch content {
            case .new(let draft):
                PaneHeader("New project")
                page { NewProjectGroups(session: session, draft: draft) }
                CreateBar(session: session, draft: draft)
            case .existing(let project):
                PaneHeader {
                    GlyphIcon(project.icon)
                    PaneTitle(title: project.name)
                    Spacer()
                    Button("New Chat") { session.select(.newChat(project: project.id)) }
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                }
                page { ProjectGroups(session: session, project: project).id(project.id) }
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
    }

    private func page(@ViewBuilder _ groups: () -> some View) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xl) { groups() }
                .frame(maxWidth: AitvarasTokens.Layout.settingsWidth, alignment: .leading)
                .padding(AitvarasTokens.Space.xl)
                .frame(maxWidth: .infinity)
        }
    }
}

/// Create Project, and what is still missing.
private struct CreateBar: View {
    let session: AppSession
    let draft: ProjectDraft

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            if let missing = draft.missing {
                Text(missing)
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            Spacer()
            Button("Cancel") { session.cancelNewProject() }
                .buttonStyle(.aitvaras(.secondary))
                .keyboardShortcut(.cancelAction)
            Button("Create Project") { Task { await session.create(draft) } }
                .buttonStyle(.aitvaras(.primary))
                .keyboardShortcut(.defaultAction)
                .disabled(draft.missing != nil || draft.creating)
        }
        .frame(maxWidth: AitvarasTokens.Layout.settingsWidth)
        .padding(AitvarasTokens.Space.xl)
        .frame(maxWidth: .infinity)
    }
}

// MARK: The groups both use

private struct NameGroup<Icon: View>: View {
    @Binding var name: String
    @Binding var instructions: String
    var fixedName = false
    var commit: () -> Void = {}
    @ViewBuilder let icon: Icon
    @FocusState private var focused: Field?

    private enum Field { case name, instructions }

    var body: some View {
        SettingsGroup(title: "Project") {
            SettingsRow(label: "Name", hint: fixedName ? "General keeps its name." : "") {
                TextField("Name", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .frame(maxWidth: AitvarasTokens.Layout.sidebarWidth)
                    .focused($focused, equals: .name)
                    .disabled(fixedName)
                    .onSubmit(commit)
            }
            icon
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
                Text("Instructions").font(.aitvaras(.body))
                Text("What every agent in this project is told. Optional.")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                TextEditor(text: $instructions)
                    .font(.aitvaras(.body))
                    .scrollContentBackground(.hidden)
                    .padding(AitvarasTokens.Space.s)
                    .frame(minHeight: AitvarasTokens.Layout.instructionsHeight)
                    .background(AitvarasTokens.Color.Fill.secondary, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
                    .focused($focused, equals: .instructions)
                    .accessibilityLabel("Instructions")
            }
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.md)
        }
        .onChange(of: focused) { old, _ in if old != nil { commit() } }
    }
}

private struct IconRow: View {
    let session: AppSession
    let project: ProjectRow
    @State private var choosing = false

    var body: some View {
        SettingsRow(label: "Icon", hint: project.glyphChosen ? "" : "Aitvaras picked it.") {
            Button { choosing = true } label: { GlyphIcon(project.icon) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
                .accessibilityLabel("Icon: \(project.icon.rawValue)")
                .popover(isPresented: $choosing, arrowEdge: .bottom) {
                    ProjectIconPicker(project: project) { icon in
                        session.setIcon(icon, for: project.id)
                        choosing = false
                    }
                    .pickerSurface()
                }
        }
    }
}

/// A device's folder: its path, or why there is none, and what can be done.
private struct FolderRow<Actions: View>: View {
    let name: String
    let path: String?
    var note = "No folder"
    /// How it stands there (pages.md, "How a folder stands").
    var state: String?
    var downloading = false
    @ViewBuilder let actions: Actions

    private var hint: String {
        [path.map { ($0 as NSString).abbreviatingWithTildeInPath } ?? note, state].compactMap(\.self).joined(separator: "\n")
    }

    var body: some View {
        SettingsRow(label: name, hint: hint) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                if downloading { ProgressView().controlSize(.small) }
                actions
            }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
        }
        .help(path ?? note)
    }
}

/// What new chats start with: the agent and its model, and the mode.
private struct StartGroup: View {
    let session: AppSession
    let agent: ModelChoice?
    let mode: ChatMode?
    /// Shown while nothing is fixed: what was used last.
    let last: ModelChoice?
    let setAgent: (ModelChoice?) -> Void
    let setMode: (ChatMode?) -> Void

    var body: some View {
        SettingsGroup(title: "New chats start with") {
            SettingsRow(label: "Agent", hint: agent == nil ? "The one you used last." : "") {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    if agent != nil {
                        Button("Use the Last One") { setAgent(nil) }
                            .buttonStyle(.aitvaras(.plain, size: .sm))
                    }
                    ModelChip(
                        choice: agent ?? last ?? ModelChoice(agent: .claudeCode, model: "", effort: ""),
                        models: session.agentModels(on: .mac), agents: session.agents(on: .mac),
                        accounts: session.accounts(on: .mac) ?? [], picksAccount: false,
                        local: session.localModels(on: .mac)
                    ) { setAgent($0) }
                }
            }
            SettingsRow(label: "Permissions", hint: mode == nil ? "The ones you used last." : mode?.explanation ?? "") {
                SegmentedControl(
                    label: "Permissions", options: [(nil, "Last used"), (.ask, "Ask"), (.auto, "Auto")],
                    selection: Binding(get: { mode }, set: { setMode($0) }))
                    .fixedSize()
            }
        }
        .task { await session.loadAgentModels() }
    }
}

/// Who reviews what the project's chats changed (chat.md, "Review with fresh eyes").
private struct ReviewGroup: View {
    let session: AppSession
    let reviewer: ModelChoice?
    let always: SettingRow?
    let setReviewer: (ModelChoice?) -> Void
    let change: (String, String?) -> Void

    var body: some View {
        SettingsGroup(title: "Review") {
            SettingsRow(label: "Reviewer", hint: reviewer == nil ? "Same as the chat." : "") {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    if reviewer != nil {
                        Button("Same as the Chat") { setReviewer(nil) }
                            .buttonStyle(.aitvaras(.plain, size: .sm))
                    }
                    ModelChip(
                        choice: reviewer ?? ModelChoice(agent: .claudeCode, model: "", effort: ""),
                        models: session.agentModels(on: .mac), agents: session.agents(on: .mac),
                        accounts: session.accounts(on: .mac) ?? [], picksAccount: false,
                        local: session.localModels(on: .mac)
                    ) { setReviewer($0) }
                }
            }
            if let always { SettingControlRow(row: always, change: change) }
        }
    }
}

// MARK: A new project

private struct NewProjectGroups: View {
    let session: AppSession
    @Bindable var draft: ProjectDraft
    /// Where the default folder would be, for the name typed.
    @State private var standard: String?
    @State private var last: ModelChoice?

    var body: some View {
        NameGroup(name: $draft.name, instructions: $draft.instructions) {}
        SettingsGroup(title: "Folders") {
            FolderRow(name: "This Mac", path: macPath, note: draft.macFolder == .none ? "Not on this Mac" : "~/Aitvaras/Projects") {
                Button("Choose…") {
                    FolderPanel.pick("Agents in the project work in this folder.") { path in
                        Task { await draft.chooseMacFolder(path) }
                    }
                }
                if draft.macFolder != .standard {
                    Button("Use Default") { draft.macFolder = .standard }
                }
                if draft.macFolder != .none {
                    Button("Remove") {
                        draft.macFolder = .none
                        draft.leaveOut(session.deviceId(of: .mac))
                    }
                }
            }
            ForEach(session.devices.filter { draft.deviceFolders.keys.contains($0.id) }) { device in
                let path = draft.deviceFolders[device.id] ?? nil
                // One that went away keeps its row, to be removed.
                FolderRow(
                    name: device.name, path: path ?? "~/Aitvaras/Projects/\(draft.trimmedName)",
                    state: device.takesChats ? nil : device.isOnline ? "Not allowed" : device.row.status
                ) {
                    if device.takesChats {
                        Button("Choose…") { choose(device) }
                        if path != nil {
                            Button("Use Default") { draft.setFolder(nil, isGit: false, on: device.id) }
                        }
                    }
                    Button("Remove") { draft.leaveOut(device.id) }
                }
            }
            .onChange(of: session.devices.map(\.id), initial: true) { _, paired in draft.keepOnly(paired: paired, thisMac: session.deviceId) }
            let others = session.devices.filter { $0.takesChats && !draft.deviceFolders.keys.contains($0.id) }
            if !others.isEmpty {
                SettingsRow(label: "Another device", hint: "Chats can run on every device with a folder.") {
                    Menu("Add Device…") {
                        ForEach(others) { device in
                            Button(device.name) { draft.deviceFolders[device.id] = .some(nil) }
                        }
                    }
                    .fixedSize()
                }
            }
        }
        .task(id: draft.trimmedName) {
            let name = draft.trimmedName
            guard !name.isEmpty else { standard = nil; return }
            // Not for every letter.
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled else { return }
            standard = try? await session.core.defaultProjectFolder(name: name)
        }
        FilesGroup(
            storage: draft.files, runsOn: draft.runsOn, mirrors: draft.mirrors, session: session, devices: chosen,
            setStorage: { draft.storage = $0 }, setRunsOn: { draft.runsOn = $0 }, setMirrors: { draft.mirrors = $0 },
            viewFiles: nil) {}
        let servers = session.settings.mcpServers.rows
        if !servers.isEmpty {
            SettingsGroup(title: "MCP servers") {
                ForEach(servers, id: \.id) { server in
                    SettingsRow(label: server.name) {
                        Toggle(server.name, isOn: Binding(
                            get: { draft.servers[server.id] ?? server.allProjects },
                            set: { draft.servers[server.id] = $0 }))
                            .toggleStyle(.aitvaras)
                            .labelsHidden()
                    }
                }
            }
        }
        StartGroup(
            session: session, agent: draft.agent, mode: draft.mode, last: last,
            setAgent: { draft.agent = $0 }, setMode: { draft.mode = $0 })
            .task { last = await session.newChatModel(in: nil) }
    }

    /// The devices that get a folder.
    private var chosen: [NamedDevice] {
        NamedDevice.all(session).filter {
            $0.id == session.deviceId(of: .mac) ? draft.macFolder != .none : draft.deviceFolders.keys.contains($0.id)
        }
    }

    private var macPath: String? {
        switch draft.macFolder {
        case .standard: standard
        case .existing(let path): path
        case .none: nil
        }
    }

    private func choose(_ device: PairedDevice) {
        session.pickingFolder = FolderRequest(
            name: draft.trimmedName.isEmpty ? "the project" : draft.trimmedName, device: device,
            start: draft.deviceFolders[device.id] ?? nil
        ) { draft.setFolder($0, isGit: $1, on: device.id) }
    }
}

// MARK: An existing one

private struct ProjectGroups: View {
    let session: AppSession
    let project: ProjectRow
    @State private var name = ""
    @State private var instructions = ""
    /// What the core has, to tell a change here from one on another device.
    @State private var stored = (name: "", instructions: "")
    @State private var own: ProjectSettings?
    @State private var last: ModelChoice?

    var body: some View {
        NameGroup(name: $name, instructions: $instructions, fixedName: project.isGeneral, commit: commit) {
            IconRow(session: session, project: project)
        }
            .onAppear(perform: load)
            .onChange(of: project.name) { load() }
            .onChange(of: project.instructions) { load() }
            .onDisappear(perform: commit)
        folders
        if !project.isGeneral { ProjectFilesGroup(session: session, project: project) }
        StartGroup(
            session: session, agent: own?.agent, mode: own?.mode, last: last, setAgent: setAgent, setMode: setMode)
            .task {
                own = ProjectSettings(project: project.id, core: session.core)
                last = await session.newChatModel(in: project.id)
            }
            .onDisappear { own?.close() }
        ReviewGroup(
            session: session, reviewer: own?.reviewer, always: own?.reviewsAlways, setReviewer: setReviewer,
            change: { session.settings.set($0, $1, project: project.id) })
        BuildsGroup(session: session, project: project, setup: project.storage == .git ? own?.setup : nil)
        servers
        links
        grants
        if !project.isGeneral {
            SettingsGroup(title: "Delete") {
                SettingsRow(label: "Delete this project", hint: "Its folders and their files stay.") {
                    Button("Delete Project…") { session.requestProjectDeletion(project) }
                        .buttonStyle(.aitvaras(.destructive, size: .sm))
                }
            }
        }
    }

    private func load() {
        // What is being typed stays; the rest follows the core.
        if name == stored.name { name = project.name }
        if instructions == stored.instructions { instructions = project.instructions }
        stored = (project.name, project.instructions)
    }

    private func commit() {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            name = stored.name
        } else if trimmed != stored.name, !project.isGeneral {
            session.rename(project.id, to: trimmed)
            stored.name = trimmed
            name = trimmed
        }
        if instructions != stored.instructions {
            session.setInstructions(instructions, for: project.id)
            stored.instructions = instructions
        }
    }

    private func setAgent(_ choice: ModelChoice?) {
        if let choice {
            for (id, json) in AppSession.startSettings(agent: choice, mode: nil) {
                session.settings.set(id, json, project: project.id)
            }
        } else {
            for id in [SettingIds.projectAgent, SettingIds.projectModel, SettingIds.projectEffort] {
                session.settings.set(id, nil, project: project.id)
            }
        }
    }

    private func setReviewer(_ choice: ModelChoice?) {
        let quoted = { (text: String?) in text.map(SettingJSON.quoted) }
        session.settings.set(SettingIds.reviewAgent, quoted(choice?.agent.backend), project: project.id)
        session.settings.set(SettingIds.reviewModel, quoted(choice?.model), project: project.id)
        session.settings.set(SettingIds.reviewEffort, quoted(choice?.effort), project: project.id)
    }

    private func setMode(_ mode: ChatMode?) {
        guard let mode else { return session.settings.set(SettingIds.projectMode, nil, project: project.id) }
        for (id, json) in AppSession.startSettings(agent: nil, mode: mode) {
            session.settings.set(id, json, project: project.id)
        }
    }

    private var folders: some View {
        SettingsGroup(title: "Folders") {
            let git = project.storage == .git
            FolderRow(
                name: "This Mac", path: project.folder, note: project.isGeneral ? "Aitvaras's own" : "No folder",
                state: project.setup?.line(git: git), downloading: project.setup?.state == .downloading
            ) {
                if let again = project.setup?.state.again(git: git, copies: copies(to: session.deviceId(of: .mac))) {
                    Button(again) { session.setUp(project.id, on: .mac) }
                }
                Button("Choose…") { session.chooseFolder(for: project.id, on: .mac) }
                if let folder = project.folder {
                    Button("Show") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                    }
                    .help("Show in Finder")
                    Button("Remove") { session.setFolder(nil, for: project.id, on: .mac) }
                } else if !project.isGeneral {
                    Button("Use Default") { session.createDefaultFolder(for: project) }
                }
            }
            ForEach(session.devices) { device in
                let folder = device.folder(for: project.id)
                let blocked = device.isOnline && device.isBlocked
                let setup = device.takesChats ? device.projects.rows.first { $0.id == project.id }?.setup : nil
                FolderRow(
                    name: device.name, path: device.isOnline && !blocked ? folder : nil,
                    note: blocked ? "Not allowed" : device.isOnline ? "No folder" : device.row.status,
                    state: setup?.line(git: git), downloading: setup?.state == .downloading
                ) {
                    if blocked {
                        Button("Allow…") { session.showDevice(.device(device.id)) }
                    } else if device.isOnline {
                        if let again = setup?.state.again(git: git, copies: copies(to: device.id)) {
                            Button(again) { session.setUp(project.id, on: .device(device.id)) }
                        }
                        Button("Choose…") { session.chooseFolder(for: project.id, on: .device(device.id)) }
                        if folder == nil {
                            Button("Use Default") { session.createDefaultFolder(for: project.id, on: device) }
                        } else {
                            Button("Remove") { session.setFolder(nil, for: project.id, on: .device(device.id)) }
                        }
                    }
                }
            }
        }
    }

    /// The project is to live only on `device`, which copies the files there
    /// when asked.
    private func copies(to device: String?) -> Bool {
        if case .oneDevice(let only) = project.storage { only == device } else { false }
    }

    @ViewBuilder private var servers: some View {
        let all = session.settings.mcpServers.rows.compactMap { server in
            server.projects.first { $0.projectId == project.id }.map { (server: server, on: $0.on) }
        }
        if !all.isEmpty {
            SettingsGroup(title: "MCP servers") {
                ForEach(all, id: \.server.id) { item in
                    SettingsRow(label: item.server.name) {
                        Toggle(item.server.name, isOn: Binding(
                            get: { item.on },
                            set: { session.settings.setServer(item.server, on: $0, in: project.id) }))
                            .toggleStyle(.aitvaras)
                            .labelsHidden()
                    }
                }
            }
        }
    }

    @ViewBuilder private var links: some View {
        let linked = Set(project.links.map(\.id))
        let others = session.projects.rows.filter { $0.id != project.id && !linked.contains($0.id) }
        if !linked.isEmpty || !others.isEmpty {
            SettingsGroup(title: "Linked projects") {
                ForEach(project.links, id: \.id) { other in
                    SettingsRow(label: other.name, hint: "Chats here can read its files, not change them.") {
                        Button("Remove") { session.link(project.id, reads: other.id, linked: false) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                }
                if !others.isEmpty {
                    SettingsRow(
                        label: "Read another project",
                        hint: linked.isEmpty ? "Lets chats here read its files, not change them." : ""
                    ) {
                        Menu("Link…") {
                            ForEach(others, id: \.id) { other in
                                Button(other.name) { session.link(project.id, reads: other.id, linked: true) }
                            }
                        }
                        .fixedSize()
                    }
                }
            }
        }
    }

    @ViewBuilder private var grants: some View {
        let own = session.settings.grants.rows.filter { $0.projectId == project.id }
        if !own.isEmpty {
            SettingsGroup(title: "Always allowed here") {
                ForEach(own, id: \.id) { grant in
                    SettingsRow(label: grant.tool, hint: grant.hint ?? "", mono: grant.folder != nil) {
                        Button("Remove") { session.settings.removeGrant(grant) }
                            .buttonStyle(.aitvaras(.secondary, size: .sm))
                    }
                }
            }
        }
    }
}

/// A device by the ID other devices know.
private struct NamedDevice {
    let id: String
    let name: String

    /// This Mac and every paired device.
    @MainActor static func all(_ session: AppSession) -> [NamedDevice] {
        ([.mac] + session.devices.map { Place.device($0.id) }).compactMap { place in
            session.deviceId(of: place).map { NamedDevice(id: $0, name: session.name(of: place)) }
        }
    }
}

extension ProjectSetup {
    /// What the row says under the path; the core's sentence stays whole.
    func line(git: Bool) -> String? {
        if state == .ready { return git ? state.word : nil }
        return problem.isEmpty ? state.word : "\(state.word). \(problem)"
    }
}

extension SetupState {
    var word: String {
        switch self {
        case .ready: "Ready"
        case .downloading: "Downloading"
        case .needsSignIn: "Needs sign-in"
        case .folderEmpty: "Folder empty"
        case .waitingForDevice: "Waiting for another device"
        case .otherFiles: "Other files in the folder"
        case .insideRepository: "Inside another repository"
        case .failed: "Didn't work"
        }
    }

    /// The button that gets the code or looks again; with other files, the
    /// row's Choose… is the one that helps.
    func again(git: Bool, copies: Bool = false) -> String? {
        switch self {
        case .needsSignIn, .waitingForDevice, .failed: "Try Again"
        case .folderEmpty: copies ? "Copy Files" : git ? "Get the Code" : "Check Again"
        case .ready, .downloading, .otherFiles, .insideRepository: nil
        }
    }
}

/// An existing project's files: every change counts at once.
private struct ProjectFilesGroup: View {
    let session: AppSession
    let project: ProjectRow

    var body: some View {
        let storage = project.storage ?? .linkedFolder
        FilesGroup(
            storage: storage, runsOn: project.runsOn ?? .thisDevice, mirrors: project.mirrors ?? .allDevices,
            session: session, devices: NamedDevice.all(session),
            setStorage: { session.setStorage($0, for: project.id) },
            setRunsOn: { session.setRunsOn($0, for: project.id) },
            setMirrors: { session.setMirrors($0, for: project.id) }, viewFiles: viewFiles
        ) {
            if storage == .git { WorktreesRow(session: session, project: project) }
        }
        .task(id: storage) { if storage == .git { session.refreshUnownedWorktrees() } }
    }

    /// Opens the folder on the other device the project lives on, while
    /// that one can be used.
    private var viewFiles: (name: String, open: () -> Void)? {
        guard case .oneDevice(let id) = project.storage,
              let device = session.devices.first(where: { $0.id == id }), device.takesChats
        else { return nil }
        return (device.name, { session.viewingFiles = FilesRequest(project: project.id, name: project.name, device: device) })
    }
}

private struct WorktreesRow: View {
    let session: AppSession
    let project: ProjectRow

    /// Where chats' own worktrees go, and the ones no chat uses. Those are
    /// listed, never removed.
    var body: some View {
        let unowned = session.unownedWorktrees[project.id] ?? []
        SettingsRow(
            label: "Worktrees", hint: unowned.isEmpty ? "Every worktree belongs to a chat." : "No chat uses \(unowned.count) of them."
        ) {
            Menu("Folder…") {
                Button("Choose…") {
                    FolderPanel.pick("New worktrees of \(project.name)'s chats go into this folder.") {
                        session.setWorktreeFolder($0, for: project.id)
                    }
                }
                Button("Use Default") { session.setWorktreeFolder(nil, for: project.id) }
                if !unowned.isEmpty {
                    Section("No chat uses these") {
                        ForEach(unowned, id: \.self) { path in
                            Button((path as NSString).lastPathComponent) {
                                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                            }
                        }
                    }
                }
            }
            .fixedSize()
        }
    }
}

/// How the project's files reach other devices, where new chats start,
/// worktrees and copies of chats (projects.md, "Storage modes").
private struct FilesGroup<Worktrees: View>: View {
    let storage: ProjectStorage
    let runsOn: NewChatsRunOn
    let mirrors: ProjectMirrors
    let session: AppSession
    /// Where the files or new chats can be.
    let devices: [NamedDevice]
    let setStorage: (ProjectStorage) -> Void
    let setRunsOn: (NewChatsRunOn) -> Void
    let setMirrors: (ProjectMirrors) -> Void
    /// "Files on *device*": the device's name and what opens its folder.
    let viewFiles: (name: String, open: () -> Void)?
    @ViewBuilder let worktrees: Worktrees

    /// Copies can be on every device, with or without a folder.
    private var everyDevice: [NamedDevice] { NamedDevice.all(session) }

    var body: some View {
        SettingsGroup(title: "Files and devices") {
            SettingsRow(label: "Files", hint: storageHint) {
                Picker("Files", selection: Binding(get: { storage }, set: setStorage)) {
                    Text("Git").tag(ProjectStorage.git)
                    Text("I sync it myself").tag(ProjectStorage.linkedFolder)
                    ForEach(devices, id: \.id) { Text("Only on \($0.name)").tag(ProjectStorage.oneDevice(device: $0.id)) }
                }
                .labelsHidden()
                .fixedSize()
            }
            if let viewFiles {
                SettingsRow(label: "Files on \(viewFiles.name)", hint: "Look through them and open a copy.") {
                    Button("View Files…", action: viewFiles.open)
                        .buttonStyle(.aitvaras(.secondary, size: .sm))
                }
            }
            SettingsRow(label: "New chats run on") {
                Picker("New chats run on", selection: Binding(get: { runsOn }, set: setRunsOn)) {
                    Text("The device you start them on").tag(NewChatsRunOn.thisDevice)
                    ForEach(devices, id: \.id) { Text($0.name).tag(NewChatsRunOn.device(device: $0.id)) }
                }
                .labelsHidden()
                .fixedSize()
            }
            worktrees
            SettingsRow(label: "Copies of chats", hint: "Read-only, for when the device that runs them is offline.") {
                mirrorsMenu
            }
        }
    }

    private var storageHint: String {
        switch storage {
        case .linkedFolder: "A folder per device. Aitvaras copies nothing."
        case .git: "Each device downloads the code by itself. Unpushed work and ignored files such as .env don't come along."
        case .oneDevice: "The files and chats stay there. Other devices can view the files."
        }
    }

    private var selected: [String]? {
        if case .selected(let ids) = mirrors { ids } else { nil }
    }

    private var mirrorsTitle: String {
        switch mirrors {
        case .allDevices: "On all devices"
        case .off: "Off"
        case .selected(let ids): ids.count == 1 ? "On 1 device" : "On \(ids.count) devices"
        }
    }

    private var mirrorsMenu: some View {
        Menu(mirrorsTitle) {
            Button("On All Devices") { setMirrors(.allDevices) }
            Section("Only On") {
                ForEach(everyDevice, id: \.id) { device in toggle(device.id, device.name) }
                // Named, but not paired with this Mac (anymore): listed so
                // it can be taken off.
                ForEach((selected ?? []).filter { id in !everyDevice.contains { $0.id == id } }, id: \.self) { id in
                    toggle(id, session.ownerName(ofDevice: id))
                }
                if let selected, selected.count < 2 {
                    Text("Include a device that's always on, like the server, so copies reach the others.")
                }
            }
            Button("Off") { setMirrors(.off) }
        }
        .fixedSize()
    }

    private func toggle(_ id: String, _ name: String) -> some View {
        Toggle(name, isOn: Binding(
            get: { selected?.contains(id) ?? false },
            set: {
                setMirrors(ProjectHeaderMirrors.setting(toggling: id, in: selected ?? [], on: $0))
            }))
    }
}

/// What agents' builds need here (pages.md, "Builds").
private struct BuildsGroup: View {
    let session: AppSession
    let project: ProjectRow
    /// `nil` where chats have no worktrees.
    let setup: SettingRow?

    var body: some View {
        SettingsGroup(title: "Builds") {
            if let setup, case .text(let maxLength) = setup.control {
                SettingsRow(label: setup.name, hint: setup.hint) {
                    SettingTextField(row: setup, maxLength: Int(maxLength), mono: true) { id, json in
                        session.settings.set(id, json, project: project.id)
                    }
                }
            }
            CacheRow(session: session, project: project.id, place: .mac)
            ForEach(session.devices.filter { $0.takesChats && $0.details != nil }, id: \.id) { device in
                if device.needsUpdateForUpkeep {
                    SettingsRow(label: "Build caches", hint: "\(device.name) needs an update to show this") {}
                } else {
                    CacheRow(session: session, project: project.id, place: .device(device.id))
                }
            }
        }
    }
}

/// How much agents' builds downloaded in a project on one device.
struct CacheRow: View {
    let session: AppSession
    let project: String
    let place: Place
    @State private var size: Result<UInt64, Error>?
    @State private var clearing = false
    @State private var cleared = 0

    var body: some View {
        SettingsRow(label: "Build caches", hint: Self.hint(size, on: place == .mac ? "this Mac" : session.name(of: place))) {
            Button("Clear") {
                clearing = true
                Task {
                    await session.clearCaches(of: project, on: place)
                    clearing = false
                    cleared += 1
                }
            }
            .buttonStyle(.aitvaras(.secondary, size: .sm))
            .disabled(clearing || ((try? size?.get()) ?? 0) == 0)
            .help("The next build downloads what it needs again")
        }
        .task(id: cleared) {
            do {
                size = .success(try await session.cacheSize(of: project, on: place))
            } catch {
                size = .failure(error)
            }
        }
    }

    static func hint(_ size: Result<UInt64, Error>?, on device: String) -> String {
        switch size {
        case nil: "On \(device)"
        case .success(0): "Empty on \(device)"
        case .success(let bytes):
            "\(Int64(clamping: bytes).formatted(.byteCount(style: .file))) on \(device)"
        case .failure(let error): AppSession.describe(error)
        }
    }
}
