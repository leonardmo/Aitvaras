import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// Projects and their chats in one list (chat.md, "Sidebar"): each project
/// shows its five most recent chats plus every running or waiting one, and
/// the selected chat always stays visible.
struct SidebarView: View {
    let session: AppSession
    @State private var naming = false
    @State private var newName = ""
    @State private var renaming = false
    @State private var renameTarget: PlacedChat?
    @State private var chatName = ""
    @State private var expandedArchives: Set<String> = []
    /// Projects showing all their chats.
    @State private var expanded: Set<String> = []

    static let recentChats = 5

    private var selection: Binding<SidebarSelection?> {
        Binding(
            get: { session.selection },
            set: { if let new = $0 { session.select(new) } })
    }

    var body: some View {
        VStack(spacing: 0) {
            List(selection: selection) {
                Label("Activity", systemImage: "list.bullet.rectangle")
                    .badge(session.allApprovals.count)
                    .tag(SidebarSelection.activity)
                Label("Devices", systemImage: "laptopcomputer.and.iphone")
                    .badge(session.devices.filter { $0.row.link == .updateNeeded }.count)
                    .tag(SidebarSelection.devices)
                ForEach(session.projects.rows, id: \.id) { project in
                    Section {
                        projectChats(project)
                    } header: {
                        ProjectHeader(project: project, session: session)
                    }
                }
            }
            .listStyle(.sidebar)

            HStack(spacing: AitvarasTokens.Space.md) {
                Spacer()
                Button {
                    newName = ""
                    naming = true
                } label: {
                    Image(systemName: "folder.badge.plus")
                }
                .buttonStyle(.plain)
                .help("New project")
            }
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .padding(AitvarasTokens.Space.md)
        }
        .alert("New project", isPresented: $naming) {
            TextField("Name", text: $newName)
            Button("Create") { session.createProject(named: newName) }
                .keyboardShortcut(.defaultAction)
            Button("Cancel", role: .cancel) {}
        }
        .alert("Rename chat", isPresented: $renaming, presenting: renameTarget) { placed in
            TextField("Title", text: $chatName)
            Button("Rename") {
                session.rename(placed.chat.id, on: placed.place, title: chatName)
            }
            .keyboardShortcut(.defaultAction)
            Button("Cancel", role: .cancel) {}
        }
    }

    @ViewBuilder
    private func projectChats(_ project: ProjectRow) -> some View {
        let all = session.chats(in: project.id)
        let active = all.filter { !$0.chat.archived }
        let archived = all.filter { $0.chat.archived }
        let shown = Self.visible(
            active, showAll: expanded.contains(project.id), selected: session.selection)
        ForEach(shown, content: chatRow)
        if active.count > Self.recentChats {
            let showingAll = expanded.contains(project.id)
            Button(showingAll ? "Show less" : "Show more (\(active.count - shown.count))") {
                if showingAll { expanded.remove(project.id) } else { expanded.insert(project.id) }
            }
            .buttonStyle(.plain)
            .font(.system(size: AitvarasTokens.Text.footnote))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        if !archived.isEmpty {
            let open = expandedArchives.contains(project.id)
            Button {
                if open {
                    expandedArchives.remove(project.id)
                } else {
                    expandedArchives.insert(project.id)
                }
            } label: {
                Label("Archived (\(archived.count))", systemImage: open ? "chevron.down" : "chevron.right")
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "Expanded" : "Collapsed")
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)

            let visible = open ? archived : archived.filter { $0.selection == session.selection }
            ForEach(visible, content: chatRow)
        }
    }

    private func chatRow(_ placed: PlacedChat) -> some View {
        ChatRow(
            chat: placed.chat,
            device: placed.place.deviceId.flatMap { session.device($0) },
            mirror: placed.mirror.map {
                MirrorLabel(owner: session.ownerName(of: $0), online: session.isOnline(owner: $0.owner))
            }
        )
        .tag(placed.selection)
        .contextMenu { chatMenu(placed) }
    }

    @ViewBuilder
    private func chatMenu(_ placed: PlacedChat) -> some View {
        let chat = placed.chat
        if let mirror = placed.mirror {
            Button("Continue Here") { Task { await session.continueHere(mirror) } }
        } else {
            Button("Rename…") {
                renameTarget = placed
                chatName = chat.title
                renaming = true
            }
            .disabled(chat.state == .moving)
            Button(chat.archived ? "Unarchive" : "Archive") {
                session.setArchived(!chat.archived, for: chat.id, on: placed.place)
            }
            .disabled([.running, .needsYou, .moving].contains(chat.state))
            Button("Delete Chat…", role: .destructive) { Task { await session.delete(placed) } }
                .disabled([.running, .needsYou, .moving].contains(chat.state))
        }
    }

    /// The five most recent, plus running or waiting ones and the selected
    /// chat, in the list's order.
    static func visible(_ chats: [PlacedChat], showAll: Bool, selected: SidebarSelection?) -> [PlacedChat] {
        if showAll { return chats }
        return chats.enumerated().filter { index, placed in
            index < recentChats || placed.chat.state == .running || placed.chat.state == .needsYou
                || placed.selection == selected
        }.map(\.element)
    }
}

private struct ProjectHeader: View {
    let project: ProjectRow
    let session: AppSession
    /// The device whose folder picker is open.
    @State private var picking: PairedDevice?

    /// Folders on paired devices, for the tooltip.
    private var otherFolders: [(String, String)] {
        session.devices.compactMap { device in device.folder(for: project.id).map { (device.name, $0) } }
    }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.xs) {
            Text(project.name)
            if project.folder != nil {
                Image(systemName: "folder")
                    .help(project.folder ?? "")
            }
            if !otherFolders.isEmpty {
                Image(systemName: "server.rack")
                    .help(otherFolders.map { "\($0.0): \($0.1)" }.joined(separator: "\n"))
            }
            Spacer()
            Menu {
                Section("This Mac") {
                    Button("Choose Folder…") { chooseFolder() }
                    if let folder = project.folder {
                        Button("Show in Finder") {
                            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                        }
                        Button("Remove Folder") { session.setFolder(nil, for: project.id) }
                    }
                }
                ForEach(session.devices.filter(\.isOnline), id: \.id) { device in
                    Section(device.name) {
                        Button("Choose Folder…") { picking = device }
                        if device.folder(for: project.id) == nil {
                            Button("Use the Default Folder") {
                                session.createDefaultFolder(for: project.id, on: device)
                            }
                        } else {
                            Button("Remove Folder") {
                                session.setFolder(nil, for: project.id, on: .device(device.id))
                            }
                        }
                    }
                }
                if !project.isGeneral {
                    Divider()
                    storageMenu
                    runsOnMenu
                }
                mirrorsMenu
            } label: {
                Image(systemName: "ellipsis")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help(project.folder.map { "Agents work in \($0)" }
                ?? (project.isGeneral ? "Agents work in Aitvaras's own folder" : "No folder chosen yet"))
            Button {
                session.select(.newChat(project: project.id))
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(.plain)
            .help("New chat in \(project.name)")
        }
        .sheet(item: $picking) { device in
            FolderPicker(session: session, project: project, device: device) { picking = nil }
        }
    }

    private var storage: ProjectStorage { project.storage ?? .linkedFolder }
    private var runsOn: NewChatsRunOn { project.runsOn ?? .thisDevice }

    /// How the project's files reach other devices (projects.md,
    /// "Storage modes").
    private var storageMenu: some View {
        Menu("Files") {
            Toggle("Linked Folder", isOn: binding(storage == .linkedFolder) {
                session.setStorage(.linkedFolder, for: project.id)
            })
            Toggle("Git", isOn: binding(storage == .git) {
                session.setStorage(.git, for: project.id)
            })
            Section("Only on one device") {
                ForEach(devicePlaces, id: \.self) { place in
                    if let id = session.deviceId(of: place) {
                        Toggle(session.name(of: place), isOn: binding(storage == .oneDevice(device: id)) {
                            session.setStorage(.oneDevice(device: id), for: project.id)
                        })
                    }
                }
            }
        }
    }

    /// Which device new chats start on.
    private var runsOnMenu: some View {
        Menu("New Chats Run On") {
            Toggle("The Device You Start Them On", isOn: binding(runsOn == .thisDevice) {
                session.setRunsOn(.thisDevice, for: project.id)
            })
            ForEach(devicePlaces, id: \.self) { place in
                if let id = session.deviceId(of: place) {
                    Toggle(session.name(of: place), isOn: binding(runsOn == .device(device: id)) {
                        session.setRunsOn(.device(device: id), for: project.id)
                    })
                }
            }
        }
    }

    private var mirrors: ProjectMirrors { project.mirrors ?? .allDevices }

    /// Which devices keep read-only copies of the project's chats
    /// (devices-and-sync.md, "Mirrors").
    private var mirrorsMenu: some View {
        Menu("Copies of Chats") {
            Toggle("On All Devices", isOn: binding(mirrors == .allDevices) {
                session.setMirrors(.allDevices, for: project.id)
            })
            Section("Only On") {
                ForEach(devicePlaces, id: \.self) { place in
                    if let id = session.deviceId(of: place) {
                        Toggle(session.name(of: place), isOn: Binding(
                            get: { selectedDevices?.contains(id) ?? false },
                            set: { session.setMirrors(ProjectHeaderMirrors.setting(toggling: id, in: selectedDevices ?? [], on: $0), for: project.id) }))
                    }
                }
                // Named, but not paired with this Mac (anymore): listed so
                // it can be taken off.
                ForEach(otherSelected, id: \.self) { id in
                    Toggle(session.ownerName(ofDevice: id), isOn: Binding(
                        get: { true },
                        set: { session.setMirrors(ProjectHeaderMirrors.setting(toggling: id, in: selectedDevices ?? [], on: $0), for: project.id) }))
                }
                if let selected = selectedDevices, selected.count < 2 {
                    Text("Include a device that's always on, like the server, so copies reach the others.")
                }
            }
            Toggle("Off", isOn: binding(mirrors == .off) {
                session.setMirrors(.off, for: project.id)
            })
        }
        .help("Which devices keep read-only copies of this project's chats, to read when the device that runs one is offline")
    }

    /// The named devices under "Only On", or `nil` for the other settings.
    private var selectedDevices: [String]? {
        if case .selected(let devices) = mirrors { devices } else { nil }
    }


    /// Selected devices this Mac isn't paired with.
    private var otherSelected: [String] {
        let listed = devicePlaces.compactMap { session.deviceId(of: $0) }
        return (selectedDevices ?? []).filter { !listed.contains($0) }
    }

    /// This Mac and every paired device.
    private var devicePlaces: [Place] {
        [.mac] + session.devices.map { .device($0.id) }
    }

    /// A menu checkmark that runs `choose` when picked.
    private func binding(_ on: Bool, _ choose: @escaping () -> Void) -> Binding<Bool> {
        Binding(get: { on }, set: { if $0 { choose() } })
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Choose"
        panel.message = "Agents in \(project.name) work in this folder."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        session.setFolder(url, for: project.id)
    }
}

/// How a mirrored chat's row names its owner.
struct MirrorLabel: Hashable {
    let owner: String
    let online: Bool
}

private struct ChatRow: View {
    let chat: ChatSummary
    /// The paired device that runs it; `nil` for this Mac.
    let device: PairedDevice?
    /// Set for a read-only copy of another device's chat.
    var mirror: MirrorLabel?

    /// Bold when something happened; grey when there's nothing new.
    private var emphasis: (weight: Font.Weight, color: Color) {
        switch chat.state {
        case .needsYou, .finished, .failed: (.semibold, AitvarasTokens.Color.Text.primary)
        case .running, .moving: (.regular, AitvarasTokens.Color.Text.primary)
        case .stopped, .seen: (.regular, AitvarasTokens.Color.Text.secondary)
        }
    }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            ChatGlyph(chat: chat)
            Text(chat.title)
                .font(.system(size: AitvarasTokens.Text.body, weight: emphasis.weight))
                .foregroundStyle(emphasis.color)
                .lineLimit(1)
                .contentTransition(.opacity)
                .animation(.easeIn(duration: 0.18), value: chat.title)
            Spacer(minLength: 0)
            if mirror != nil {
                Image(systemName: "doc.on.doc")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            } else if device != nil {
                Image(systemName: "server.rack")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            }
            if chat.keepAwake {
                Image(systemName: "cup.and.saucer.fill")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .help("Keeping this Mac awake until the chat continues")
                    .accessibilityLabel("Keeping this Mac awake")
            }
        }
        .frame(height: AitvarasTokens.Layout.rowHeight)
        .opacity(mirror.map { $0.online ? 1 : 0.5 } ?? device.map { $0.isOnline ? 1 : 0.5 } ?? 1)
        .help(help)
    }

    private var help: String {
        if let mirror {
            return "\(chat.title) · \(chat.agentTitle) · a copy from \(mirror.owner)\(mirror.online ? "" : " (offline)")"
        }
        return device.map {
            "\(chat.title) · \(chat.agentTitle) · on \($0.name)\($0.isOnline ? "" : " (offline)")"
        } ?? "\(chat.title) · \(chat.agentTitle)"
    }
}

enum ProjectHeaderMirrors {
    /// The setting after checking or unchecking `id` under "Only On":
    /// with no device left, copies are off.
    static func setting(toggling id: String, in devices: [String], on: Bool) -> ProjectMirrors {
        let next = toggled(id, in: devices, on: on)
        return next.isEmpty ? .off : .selected(devices: next)
    }

    /// `devices` with `id` added or removed, in a stable order.
    static func toggled(_ id: String, in devices: [String], on: Bool) -> [String] {
        let rest = devices.filter { $0 != id }
        return on ? rest + [id] : rest
    }
}

struct ChatGlyph: View {
    let chat: ChatSummary

    var body: some View {
        let glyph = AitvarasGlyph(rawValue: chat.glyph) ?? .fallback
        Image(systemName: glyph.sfSymbol)
            .font(.system(size: 15))
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
            .frame(width: AitvarasTokens.Icon.frameMd, height: AitvarasTokens.Icon.frameMd)
            .overlay(alignment: .bottomTrailing) {
                ChatStateIcon(state: chat.state)
                    .font(.system(size: AitvarasTokens.Icon.badgeSm))
            }
            .contentTransition(.opacity)
            .animation(.easeIn(duration: 0.18), value: chat.glyph)
    }
}
