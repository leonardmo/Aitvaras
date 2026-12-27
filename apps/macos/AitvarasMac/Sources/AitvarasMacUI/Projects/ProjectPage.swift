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
    @ViewBuilder let actions: Actions

    var body: some View {
        SettingsRow(label: name, hint: path.map { ($0 as NSString).abbreviatingWithTildeInPath } ?? note) {
            HStack(spacing: AitvarasTokens.Space.sm) { actions }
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
                    FolderPanel.pick("Agents in the project work in this folder.") { draft.macFolder = .existing($0) }
                }
                if draft.macFolder != .standard {
                    Button("Use Default") { draft.macFolder = .standard }
                }
                if draft.macFolder != .none {
                    Button("Remove") { draft.macFolder = .none }
                }
            }
            ForEach(session.devices.filter { draft.deviceFolders.keys.contains($0.id) }) { device in
                let path = draft.deviceFolders[device.id] ?? nil
                FolderRow(name: device.name, path: path ?? "~/Aitvaras/Projects/\(draft.trimmedName)") {
                    Button("Choose…") { choose(device) }
                    if path != nil {
                        Button("Use Default") { draft.deviceFolders[device.id] = .some(nil) }
                    }
                    Button("Remove") { draft.deviceFolders[device.id] = nil }
                }
            }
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
        ) { draft.deviceFolders[device.id] = .some($0) }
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

    private func setMode(_ mode: ChatMode?) {
        guard let mode else { return session.settings.set(SettingIds.projectMode, nil, project: project.id) }
        for (id, json) in AppSession.startSettings(agent: nil, mode: mode) {
            session.settings.set(id, json, project: project.id)
        }
    }

    private var folders: some View {
        SettingsGroup(title: "Folders") {
            FolderRow(name: "This Mac", path: project.folder, note: project.isGeneral ? "Aitvaras's own" : "No folder") {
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
                FolderRow(
                    name: device.name, path: device.isOnline && !blocked ? folder : nil,
                    note: blocked ? "Not allowed" : device.isOnline ? "No folder" : device.row.status
                ) {
                    if blocked {
                        Button("Allow…") { session.showDevice(.device(device.id)) }
                    } else if device.isOnline {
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

/// How the project's files reach other devices, where new chats start,
/// worktrees and copies of chats (projects.md, "Storage modes").
private struct ProjectFilesGroup: View {
    let session: AppSession
    let project: ProjectRow

    private var storage: ProjectStorage { project.storage ?? .linkedFolder }
    private var runsOn: NewChatsRunOn { project.runsOn ?? .thisDevice }
    private var mirrors: ProjectMirrors { project.mirrors ?? .allDevices }

    /// This Mac and every paired device, by the id other devices know.
    private var devices: [(id: String, name: String)] {
        ([.mac] + session.devices.map { Place.device($0.id) }).compactMap { place in
            session.deviceId(of: place).map { ($0, session.name(of: place)) }
        }
    }

    var body: some View {
        SettingsGroup(title: "Files and devices") {
            SettingsRow(label: "Files", hint: storageHint) {
                Picker("Files", selection: Binding(
                    get: { storage }, set: { session.setStorage($0, for: project.id) })
                ) {
                    Text("Linked folder").tag(ProjectStorage.linkedFolder)
                    Text("Git").tag(ProjectStorage.git)
                    ForEach(devices, id: \.id) { Text("Only on \($0.name)").tag(ProjectStorage.oneDevice(device: $0.id)) }
                }
                .labelsHidden()
                .fixedSize()
            }
            SettingsRow(label: "New chats run on") {
                Picker("New chats run on", selection: Binding(
                    get: { runsOn }, set: { session.setRunsOn($0, for: project.id) })
                ) {
                    Text("The device you start them on").tag(NewChatsRunOn.thisDevice)
                    ForEach(devices, id: \.id) { Text($0.name).tag(NewChatsRunOn.device(device: $0.id)) }
                }
                .labelsHidden()
                .fixedSize()
            }
            if storage == .git { worktrees }
            SettingsRow(label: "Copies of chats", hint: "Read-only, for when the device that runs them is offline.") {
                mirrorsMenu
            }
        }
        .task(id: storage) { if storage == .git { session.refreshUnownedWorktrees() } }
    }

    private var storageHint: String {
        switch storage {
        case .linkedFolder: "A folder per device, which you keep in sync."
        case .git: "Each device has its own clone. A chat's branch moves with it."
        case .oneDevice: "Chats run only there."
        }
    }

    /// Where chats' own worktrees go, and the ones no chat uses. Those are
    /// listed, never removed.
    @ViewBuilder private var worktrees: some View {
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
            Button("On All Devices") { session.setMirrors(.allDevices, for: project.id) }
            Section("Only On") {
                ForEach(devices, id: \.id) { device in toggle(device.id, device.name) }
                // Named, but not paired with this Mac (anymore): listed so
                // it can be taken off.
                ForEach((selected ?? []).filter { id in !devices.contains { $0.id == id } }, id: \.self) { id in
                    toggle(id, session.ownerName(ofDevice: id))
                }
                if let selected, selected.count < 2 {
                    Text("Include a device that's always on, like the server, so copies reach the others.")
                }
            }
            Button("Off") { session.setMirrors(.off, for: project.id) }
        }
        .fixedSize()
    }

    private func toggle(_ id: String, _ name: String) -> some View {
        Toggle(name, isOn: Binding(
            get: { selected?.contains(id) ?? false },
            set: {
                session.setMirrors(
                    ProjectHeaderMirrors.setting(toggling: id, in: selected ?? [], on: $0), for: project.id)
            }))
    }
}
