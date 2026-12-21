import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The sidebar with this Mac's chats (chat.md, "Sidebar"): each project
/// shows its five most recent chats plus every running or waiting one, and
/// the selected chat always stays visible.
struct SidebarView: View {
    let session: AppSession
    let appearance: Appearance

    static let recentChats = 5

    var body: some View {
        SettingsSwap(settings: session.selection.isSettings) {
            SidebarContent(model: model, actions: actions, appearance: appearance) { project in
                ProjectMenu(project: project, session: session) { session.requestProjectDeletion(project) }
            }
        } pages: {
            SettingsSidebar(session: session, appearance: appearance)
        }
        // For the projects' Worktrees menus.
        .task(id: session.projects.rows.filter { $0.storage == .git }.map(\.id)) {
            session.refreshUnownedWorktrees()
        }
    }

    /// What the open floating bar shows beside its icons.
    var list: some View {
        SettingsSwap(settings: session.selection.isSettings) {
            SidebarContent(model: model, actions: actions, appearance: appearance, listOnly: true) { project in
                ProjectMenu(project: project, session: session) { session.requestProjectDeletion(project) }
            }
        } pages: {
            SettingsSidebar(session: session, appearance: appearance, listOnly: true)
        }
    }

    /// The folded sidebar.
    var rail: some View {
        SidebarRail(
            selection: session.selection, waiting: session.allApprovals.count, hasNotice: notice != nil,
            actions: actions, appearance: appearance)
    }

    var model: SidebarModel {
        SidebarModel(
            projects: session.projects.rows.map {
                SidebarModel.Project(row: $0, chats: session.chats(in: $0.id))
            },
            selection: session.selection,
            waiting: session.allApprovals.count,
            notice: notice,
            marks: marks,
            unfiledChats: unfiledChats)
    }

    var actions: SidebarActions {
        SidebarActions(
            select: {
                // The open bar shows the settings pages next.
                if $0 != .settings { appearance.endPeek() }
                session.toggle($0)
            },
            openMatch: { appearance.endPeek(); session.openMatch($0, seq: $1) },
            createProject: { session.createProject(named: $0) },
            rename: { session.rename($0.chat.id, on: $0.place, title: $1) },
            archive: { session.setArchived($1, for: $0.chat.id, on: $0.place) },
            delete: { chat in Task { await session.delete(chat) } },
            setGlyph: { session.setGlyph($1.rawValue, for: $0.chat.id, on: $0.place) },
            moveTargets: { chat in
                session.moveTargets(from: chat.place).map { ($0, session.name(of: $0)) }
            },
            move: { appearance.endPeek(); session.requestMove($0.chat.id, from: $0.place, to: $1) },
            continueHere: { mirror in Task { await session.continueHere(mirror) } },
            search: { appearance.endPeek(); session.search.presented = true },
            openNotice: { appearance.endPeek(); openNotice($0) })
    }

    /// What the line above the icons says (DS4): a device that waits to
    /// be let in, then one that needs an update, then this Mac's update.
    private var notice: SidebarNotice? {
        if let waiting = session.devicesToLetIn.first {
            return SidebarNotice(kind: .waitingDevice(waiting.id), text: "\(waiting.name) wants to join", button: "Review")
        }
        if let outdated = session.devices.first(where: { $0.row.link == .updateNeeded }) {
            return SidebarNotice(kind: .device(outdated.id), text: "\(outdated.name) needs an update", button: "Open")
        }
        if case .available(let version) = session.updates.state {
            return SidebarNotice(kind: .update, text: "Aitvaras \(version) is ready", button: "Update")
        }
        return nil
    }

    private func openNotice(_ notice: SidebarNotice) {
        switch notice.kind {
        case .waitingDevice(let id):
            session.settings.location = .waitingDevice(id)
            session.select(.settings)
        case .device(let id):
            session.settings.location = .device(id)
            session.select(.settings)
        case .update:
            session.updates.requestUpdate()
        }
    }

    /// A peer can report a chat after its project was removed while the
    /// peer was offline. Keep the chat readable under its original scope.
    private var unfiledChats: [PlacedChat] {
        guard session.projects.hasLoaded else { return [] }
        let known = Set(session.projects.rows.map(\.id))
        let seen = session.chats.rows.map(\.projectId)
            + session.devices.flatMap { $0.chats.rows.map(\.projectId) }
            + session.mirrors.rows.map { $0.chat.projectId }
        return Set(seen).subtracting(known)
            .flatMap { session.chats(in: $0) }
            .sorted { ($0.chat.updatedMs, $0.id) > ($1.chat.updatedMs, $1.id) }
    }

    private func marks(_ placed: PlacedChat) -> RowMarks {
        if let mirror = placed.mirror {
            return RowMarks(
                device: session.ownerName(of: mirror), copy: true, offline: !session.isOnline(owner: mirror.owner))
        }
        guard let device = placed.place.deviceId.flatMap({ session.device($0) }) else { return RowMarks() }
        return RowMarks(device: device.name, offline: !device.isOnline)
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

/// What the sidebar shows, apart from where it comes from, so the gallery
/// shows the same sidebar from sample data.
struct SidebarModel {
    struct Project: Identifiable {
        let row: ProjectRow
        let chats: [PlacedChat]
        var id: String { row.id }

        /// The state a collapsed folder shows: the loudest one inside.
        var loudest: DotState {
            let states = chats.filter { !$0.chat.archived }.map { DotState($0.chat.state) }
            return [DotState.needsYou, .failed, .running, .finished].first(where: states.contains) ?? .seen
        }
    }

    var projects: [Project]
    var selection: SidebarSelection
    var waiting = 0
    var notice: SidebarNotice?
    var marks: (PlacedChat) -> RowMarks = { _ in RowMarks() }
    var now = Date()
    var unfiledChats: [PlacedChat] = []
}

extension SidebarModel {
    struct MatchGroup: Identifiable {
        let id: String
        let title: String
        let isProject: Bool
        let chats: [PlacedChat]
    }

    /// Search hits as the sidebar lists them: per project, then the chats
    /// without a project (a copy of a chat whose project was deleted).
    func matchGroups(_ isHit: (PlacedChat) -> Bool) -> [MatchGroup] {
        var groups = projects.compactMap { project -> MatchGroup? in
            let matches = project.chats.filter(isHit)
            return matches.isEmpty
                ? nil : MatchGroup(id: project.id, title: project.row.name, isProject: true, chats: matches)
        }
        let unfiled = unfiledChats.filter(isHit)
        if !unfiled.isEmpty {
            groups.append(MatchGroup(id: "", title: "Chats without a project", isProject: false, chats: unfiled))
        }
        return groups
    }
}

/// The chats, or the settings pages while Settings is open. The chats stay
/// underneath, so their folders and scroll position are as they were.
private struct SettingsSwap<Chats: View, Pages: View>: View {
    let settings: Bool
    @ViewBuilder let chats: Chats
    @ViewBuilder let pages: Pages

    var body: some View {
        ZStack(alignment: .top) {
            chats
                .opacity(settings ? 0 : 1)
                .allowsHitTesting(!settings)
                .accessibilityHidden(settings)
            if settings { pages.transition(.opacity) }
        }
        .animation(
            .timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.fast), value: settings)
    }
}

/// The line beside the window buttons, on top of the full sidebar.
struct SidebarHeader<Buttons: View>: View {
    @ViewBuilder let buttons: Buttons

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.xxs) {
            Spacer()
            buttons
        }
        .padding(.trailing, AitvarasTokens.Space.sm)
        .frame(height: PaneHeader<EmptyView>.height)
        .background { Color.clear.contentShape(.rect).gesture(WindowDragGesture()) }
    }
}

/// One line above the sidebar's icons with one button (DS4).
struct SidebarNotice: Equatable {
    enum Kind: Equatable {
        case waitingDevice(String)
        case device(String)
        case update
    }

    let kind: Kind
    let text: String
    let button: String
}

struct SidebarActions {
    var select: (SidebarSelection) -> Void = { _ in }
    var openMatch: (PlacedChat, UInt64) -> Void = { _, _ in }
    var createProject: (String) -> Void = { _ in }
    var rename: (PlacedChat, String) -> Void = { _, _ in }
    var archive: (PlacedChat, Bool) -> Void = { _, _ in }
    var delete: (PlacedChat) -> Void = { _ in }
    var setGlyph: (PlacedChat, AitvarasGlyph) -> Void = { _, _ in }
    /// Where a chat could move, and moving it there.
    var moveTargets: (PlacedChat) -> [(place: Place, name: String)] = { _ in [] }
    var move: (PlacedChat, Place) -> Void = { _, _ in }
    var continueHere: (MirroredChat) -> Void = { _ in }
    var search: () -> Void = {}
    var openNotice: (SidebarNotice) -> Void = { _ in }
}

struct SidebarContent<ProjectMenuItems: View>: View {
    let model: SidebarModel
    let actions: SidebarActions
    let appearance: Appearance
    /// Only the projects and chats, for the open floating bar, whose icons
    /// stand in for the rest.
    var listOnly = false
    @ViewBuilder let projectMenu: (ProjectRow) -> ProjectMenuItems

    @State var collapsed: Set<String> = []
    /// Projects showing all their chats.
    @State private var expanded: Set<String> = []
    @State private var expandedArchives: Set<String> = []
    @State private var naming = false
    /// The chat whose row is a text field.
    @State private var renaming: String?
    /// The chat whose glyph picker is open.
    @State private var choosingGlyph: String?
    @State private var hovered: String?
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(spacing: 0) {
            if !listOnly { header }
            projectList
            if listOnly {
                if let notice = model.notice { noticeLine(notice) }
            } else {
                bottomRow
            }
        }
        .padding(.horizontal, AitvarasTokens.Space.sm)
        .padding(.top, listOnly ? AitvarasTokens.Space.sm : 0)
        .padding(.bottom, AitvarasTokens.Space.sm)
        .onChange(of: naming || renaming != nil || choosingGlyph != nil) { _, busy in
            if listOnly { appearance.holdFloating(busy) }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
    }

    @ViewBuilder private var header: some View {
        SidebarHeader {
            Button(action: actions.search) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .buttonStyle(.aitvaras(.plain, shape: .icon))
            .help("Search chats (⇧⌘F)")
            .accessibilityLabel("Search chats")
            SidebarButton(appearance: appearance)
        }
        // It has its own padding.
        .padding(.trailing, -AitvarasTokens.Space.sm)

        Button { actions.select(.newChat(project: nil)) } label: {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: "square.and.pencil")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
                    .frame(width: AitvarasTokens.Icon.frameMd)
                Text("New chat").fontWeight(AitvarasTokens.FontWeight.medium)
            }
        }
        .buttonStyle(SidebarRowStyle(selected: model.selection == .newChat(project: nil)))
        .padding(.bottom, AitvarasTokens.Space.sm)
    }

    private var projectList: some View {
        ScrollView {
            LazyVStack(spacing: AitvarasTokens.Space.xxs) {
                ForEach(model.projects, content: folder)
                if !model.unfiledChats.isEmpty {
                    Text("Without a project")
                        .font(.aitvaras(.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.leading, 22)
                    ForEach(model.unfiledChats, content: chatRow)
                }
                if naming {
                    InlineName("Project name") {
                        naming = false
                        actions.createProject($0)
                    } cancel: {
                        naming = false
                    }
                } else if listOnly {
                    quietRow("New project") { naming = true }
                }
            }
        }
        .scrollIndicators(.never)
    }

    // MARK: Folders

    @ViewBuilder
    private func folder(_ project: SidebarModel.Project) -> some View {
        let open = !collapsed.contains(project.id)
        folderHead(project, open: open)
        if open {
            let active = project.chats.filter { !$0.chat.archived }
            let all = expanded.contains(project.id)
            let shown = SidebarView.visible(active, showAll: all, selected: model.selection)
            ForEach(shown, content: chatRow)
            if active.count > SidebarView.recentChats {
                quietRow(all ? "Show less" : "Show more") { toggle(project.id, in: &expanded) }
            }
            let archived = project.chats.filter(\.chat.archived)
            if !archived.isEmpty {
                let archiveOpen = expandedArchives.contains(project.id)
                quietRow("Archived (\(archived.count))", open: archiveOpen) {
                    toggle(project.id, in: &expandedArchives)
                }
                ForEach(archiveOpen ? archived : archived.filter { $0.selection == model.selection }, content: chatRow)
            }
        }
    }

    private func folderHead(_ project: SidebarModel.Project, open: Bool) -> some View {
        let row = project.row
        let hovering = hovered == project.id
        return Button { toggle(project.id, in: &collapsed) } label: {
            HStack(spacing: AitvarasTokens.Space.s) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 10, weight: AitvarasTokens.FontWeight.semibold))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .frame(width: 14)
                Image(systemName: "folder")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
                    .frame(width: AitvarasTokens.Icon.frameSm)
                Text(row.name).fontWeight(AitvarasTokens.FontWeight.semibold)
                Spacer(minLength: 0)
                if !open && !hovering {
                    StateDot(state: project.loudest)
                        .frame(width: AitvarasTokens.Icon.frameSm)
                }
            }
        }
        .buttonStyle(SidebarRowStyle(
            selected: model.selection == .newChat(project: row.id),
            trailing: hovering ? 52 : AitvarasTokens.Space.sm))
        .overlay(alignment: .trailing) {
            // Always there for the keyboard and VoiceOver, seen on hover.
            HStack(spacing: 0) {
                Menu { projectMenu(row) } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.button)
                    .menuIndicator(.hidden)
                    .help("Project options")
                    .accessibilityLabel("Options for \(row.name)")
                Button { actions.select(.newChat(project: row.id)) } label: { Image(systemName: "square.and.pencil") }
                    .help("New chat in \(row.name)")
                    .accessibilityLabel("New chat in \(row.name)")
            }
            .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
            .padding(.trailing, AitvarasTokens.Space.xs)
            .opacity(hovering ? 1 : 0)
        }
        .onHover { inside in
            if inside { hovered = project.id } else if hovered == project.id { hovered = nil }
        }
        .contextMenu { projectMenu(row) }
        .accessibilityValue(open ? "Expanded" : "Collapsed")
    }

    private func quietRow(_ title: String, open: Bool? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: AitvarasTokens.Space.xs) {
                Text(title)
                if let open {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: AitvarasTokens.FontWeight.semibold))
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
            }
            .font(.system(size: AitvarasTokens.Text.footnote))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        .buttonStyle(SidebarRowStyle(leading: 22))
        .accessibilityValue(open.map { $0 ? "Expanded" : "Collapsed" } ?? "")
    }

    private func toggle(_ id: String, in set: inout Set<String>) {
        if set.remove(id) == nil { set.insert(id) }
    }

    // MARK: Chats

    @ViewBuilder
    private func chatRow(_ placed: PlacedChat) -> some View {
        if renaming == placed.id {
            InlineName("Title", text: placed.chat.title) {
                renaming = nil
                actions.rename(placed, $0)
            } cancel: {
                renaming = nil
            }
            .padding(.leading, 22)
        } else {
            let selected = placed.selection == model.selection
            let marks = model.marks(placed)
            Button { actions.select(placed.selection) } label: {
                ChatRowLabel(placed: placed, marks: marks, now: model.now)
            }
            .buttonStyle(SidebarRowStyle(
                selected: selected, needsYou: placed.chat.state == .needsYou, leading: 22))
            .help(help(placed, marks))
            .accessibilityAddTraits(selected ? .isSelected : [])
            .contextMenu { chatMenu(placed) }
            .popover(isPresented: Binding(
                get: { choosingGlyph == placed.id }, set: { if !$0 { choosingGlyph = nil } }
            ), arrowEdge: .trailing) {
                GlyphPicker(selected: AitvarasGlyph(rawValue: placed.chat.glyph)) { glyph in
                    actions.setGlyph(placed, glyph)
                    choosingGlyph = nil
                }
            }
        }
    }

    private func help(_ placed: PlacedChat, _ marks: RowMarks) -> String {
        guard let device = marks.device else { return placed.chat.title }
        if marks.copy { return marks.offline ? "Copy from \(device), offline" : "Copy from \(device)" }
        return marks.offline ? "On \(device), offline" : "On \(device)"
    }

    @ViewBuilder
    private func chatMenu(_ placed: PlacedChat) -> some View {
        let chat = placed.chat
        if let mirror = placed.mirror {
            Button("Continue Here", systemImage: "arrow.turn.down.right") { actions.continueHere(mirror) }
                .disabled(!model.projects.contains { $0.id == placed.chat.projectId })
        } else {
            let busy = [.running, .needsYou, .moving].contains(chat.state)
            Button("Rename", systemImage: "pencil") { renaming = placed.id }
                .disabled(chat.state == .moving)
            Button("Choose Glyph…", systemImage: AitvarasGlyph(rawValue: placed.chat.glyph)?.sfSymbol ?? "face.smiling") {
                choosingGlyph = placed.id
            }
            .disabled(chat.state == .moving)
            let targets = actions.moveTargets(placed)
            if !targets.isEmpty, !chat.archived {
                Menu {
                    ForEach(targets, id: \.place) { target in
                        Button(target.name) { actions.move(placed, target.place) }
                    }
                } label: {
                    Label("Move To", systemImage: "arrow.right.circle")
                }
                .disabled(busy)
            }
            Button(chat.archived ? "Unarchive" : "Archive", systemImage: chat.archived ? "tray.and.arrow.up" : "archivebox") {
                actions.archive(placed, !chat.archived)
            }
            .disabled(busy)
            Divider()
            Button("Delete…", systemImage: "trash", role: .destructive) { actions.delete(placed) }
                .disabled(busy)
        }
    }

    // MARK: Bottom row

    private var bottomRow: some View {
        VStack(spacing: AitvarasTokens.Space.s) {
            if let notice = model.notice { noticeLine(notice) }
            AitvarasTokens.Color.Line.separator.frame(height: 1)
            HStack(spacing: AitvarasTokens.Space.xxs) {
                icon("book", "Memory", on: model.selection == .memory) { actions.select(.memory) }
                icon("waveform.path.ecg", model.waiting > 0 ? "Activity: \(model.waiting) waiting" : "Activity",
                     count: model.waiting, on: model.selection == .activity) { actions.select(.activity) }
                Spacer()
                icon(scheme == .dark ? "sun.max" : "moon", "Switch appearance (⇧⌘L)") {
                    appearance.switchMode(from: scheme == .dark)
                }
                icon("folder.badge.plus", "New project") { naming = true }
                icon("slider.horizontal.3", "Settings (⌘,)", on: model.selection == .settings) {
                    actions.select(.settings)
                }
            }
        }
        .padding(.top, AitvarasTokens.Space.xs)
    }

    private func noticeLine(_ notice: SidebarNotice) -> some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Text(notice.text)
                .font(.aitvaras(.footnote))
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 0)
            Button(notice.button) { actions.openNotice(notice) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
        }
        .padding(.leading, AitvarasTokens.Space.sm)
        .transition(.opacity)
    }

    private func icon(
        _ symbol: String, _ help: String, count: Int = 0, on: Bool = false, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: AitvarasTokens.Icon.glyph))
                .frame(width: AitvarasTokens.Layout.sidebarIconWidth)
        }
        .buttonStyle(.aitvaras(.plain, shape: .icon))
        .background(
            on ? AitvarasTokens.Color.Surface.selection : .clear, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
        .overlay(alignment: .topTrailing) {
            CountBadge(count: count).offset(x: 3, y: -2).allowsHitTesting(false)
        }
        .help(help)
        .accessibilityLabel(help)
    }
}

/// What a project's "…" and its context menu offer.
private struct ProjectMenu: View {
    let project: ProjectRow
    let session: AppSession
    let delete: () -> Void

    var body: some View {
        Group {
            Button("New Chat", systemImage: "square.and.pencil") { session.select(.newChat(project: project.id)) }
            Divider()
            Section("This Mac") {
                Button("Choose Folder…", systemImage: "folder") { chooseFolder() }
                if let folder = project.folder {
                    Button("Show in Finder", systemImage: "magnifyingglass") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                    }
                    Button("Remove Folder", systemImage: "folder.badge.minus") { session.setFolder(nil, for: project.id) }
                }
            }
            ForEach(session.devices.filter(\.isOnline), id: \.id) { device in
                Section(device.name) {
                    Button("Choose Folder…", systemImage: "folder") { session.pickingFolder = FolderRequest(project: project, device: device) }
                    if device.folder(for: project.id) == nil {
                        Button("Use the Default Folder", systemImage: "folder.badge.plus") {
                            session.createDefaultFolder(for: project.id, on: device)
                        }
                    } else {
                        Button("Remove Folder", systemImage: "folder.badge.minus") {
                            session.setFolder(nil, for: project.id, on: .device(device.id))
                        }
                    }
                }
            }
            if !project.isGeneral {
                Divider()
                storageMenu
                runsOnMenu
                if storage == .git { worktreesMenu }
            }
            mirrorsMenu
            if !project.isGeneral {
                Divider()
                Button("Delete Project…", systemImage: "trash", role: .destructive, action: delete)
            }
        }
    }

    private var storage: ProjectStorage { project.storage ?? .linkedFolder }

    /// Where chats' own worktrees go, and the ones no chat uses
    /// (chat.md, "Git, worktrees, forge"). Those are listed, never removed.
    private var worktreesMenu: some View {
        Menu {
            Button("Choose Folder for Worktrees…") { chooseWorktreeFolder() }
            Button("Use the Default Folder") { session.setWorktreeFolder(nil, for: project.id) }
            let unowned = session.unownedWorktrees[project.id] ?? []
            Section(unowned.isEmpty ? "Every worktree belongs to a chat" : "No chat uses these") {
                ForEach(unowned, id: \.self) { path in
                    Button((path as NSString).lastPathComponent) {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                    }
                    .help("Show \(path) in Finder")
                }
            }
        } label: {
            Label("Worktrees", systemImage: "arrow.triangle.branch")
        }
    }

    private func chooseWorktreeFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = true
        panel.prompt = "Choose"
        panel.message = "New worktrees of \(project.name)'s chats go into this folder."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        session.setWorktreeFolder(url.path, for: project.id)
    }
    private var runsOn: NewChatsRunOn { project.runsOn ?? .thisDevice }

    /// How the project's files reach other devices (projects.md,
    /// "Storage modes").
    private var storageMenu: some View {
        Menu {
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
        } label: {
            Label("Files", systemImage: "doc.on.doc")
        }
    }

    /// Which device new chats start on.
    private var runsOnMenu: some View {
        Menu {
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
        } label: {
            Label("New Chats Run On", systemImage: "desktopcomputer")
        }
    }

    private var mirrors: ProjectMirrors { project.mirrors ?? .allDevices }

    /// Which devices keep read-only copies of the project's chats
    /// (devices-and-sync.md, "Mirrors").
    private var mirrorsMenu: some View {
        Menu {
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
        } label: {
            Label("Copies of Chats", systemImage: "square.on.square")
        }
        .help("Devices that keep read-only copies, for when the running device is offline")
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

/// A folder to pick on a paired device.
struct FolderRequest: Identifiable {
    let project: ProjectRow
    let device: PairedDevice
    var id: String { "\(device.id)/\(project.id)" }
}
