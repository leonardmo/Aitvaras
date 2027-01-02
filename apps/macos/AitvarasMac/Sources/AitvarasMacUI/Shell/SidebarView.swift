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
        let model = model
        VStack(spacing: 0) {
            SettingsSwap(settings: session.selection.isSettings) {
                SidebarContent(model: model, actions: actions, appearance: appearance, folded: session.foldedChats) { project, rename, chooseIcon in
                    ProjectMenu(project: project, session: session, rename: rename, chooseIcon: chooseIcon) { session.requestProjectDeletion(project) }
                }
            } pages: {
                SettingsSidebar(session: session, appearance: appearance)
            }
            .frame(maxHeight: .infinity, alignment: .top)
            // Outside the swap: the way to the other pages, and back, never
            // goes away.
            SidebarBottomRow(model: model, actions: actions, appearance: appearance)
        }
        // For the projects' Worktrees menus.
        .task(id: session.projects.rows.filter { $0.storage == .git }.map(\.id)) {
            session.refreshUnownedWorktrees()
        }
    }

    /// What the open floating bar shows beside its icons.
    var list: some View {
        SettingsSwap(settings: session.selection.isSettings) {
            SidebarContent(model: model, actions: actions, appearance: appearance, listOnly: true, folded: session.foldedChats) { project, rename, chooseIcon in
                ProjectMenu(project: project, session: session, rename: rename, chooseIcon: chooseIcon) { session.requestProjectDeletion(project) }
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
                let chats = session.chats(in: $0.id)
                return SidebarModel.Project(
                    row: $0, chats: chats, away: Set(chats.filter { marks($0).away }.map(\.id)))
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
            newProject: { appearance.endPeek(); session.startNewProject() },
            rename: { session.rename($0.chat.id, on: $0.place, title: $1) },
            renameProject: { session.rename($0.id, to: $1) },
            archive: { session.setArchived($1, for: $0.chat.id, on: $0.place) },
            delete: { session.chatDeletion = $0 },
            setGlyph: { session.setGlyph($1.rawValue, for: $0.chat.id, on: $0.place) },
            setIcon: { session.setIcon($1, for: $0.id) },
            moveProject: { session.moveProject($0, to: $1) },
            moveTargets: { chat in
                session.moveTargets(from: chat.place).map { ($0, session.name(of: $0)) }
            },
            move: { appearance.endPeek(); session.requestMove($0.chat.id, from: $0.place, to: $1) },
            liftRestriction: { session.liftRestriction($0.chat.id, on: $0.place) },
            newSubchat: { appearance.endPeek(); session.newSubchat(of: $0) },
            review: { appearance.endPeek(); session.review($0) },
            stopAll: { session.stopAll($0.chat.id, on: $0.place) },
            setStartsByItself: { session.setStartsByItself($1, chat: $0.chat.id, on: $0.place) },
            continueHere: { mirror in Task { await session.continueHere(mirror) } },
            openCommand: { chat in
                appearance.endPeek()
                session.select(chat.selection)
                guard let commands = session.commands(of: chat) else { return }
                commands.running(in: chat.chat.id).map(commands.open)
            },
            search: { appearance.endPeek(); session.search.presented = true },
            openNotice: { appearance.endPeek(); openNotice($0) })
    }

    /// What the line above the icons says (DS4): a device that waits to
    /// be let in, then one that needs an update, then this Mac's update.
    private var notice: SidebarNotice? {
        if let waiting = session.devicesToLetIn.first {
            return SidebarNotice(kind: .waitingDevice(waiting.id), text: "\(waiting.name) wants to join", button: "Review")
        }
        if let ask = session.accessAsks.first {
            let on = ask.place == .mac ? "this Mac" : session.name(of: ask.place)
            return SidebarNotice(kind: .settings(ask.location), text: "\(ask.row.name) wants to use \(on)", button: "Review")
        }
        if let outdated = session.devices.first(where: { $0.row.link == .updateNeeded }) {
            return SidebarNotice(kind: .device(outdated.id), text: outdated.row.updateNotice, button: "Open")
        }
        if let unread = session.devices.first(where: { $0.isOnline && $0.row.unread }) {
            return SidebarNotice(kind: .device(unread.id), text: unread.row.unreadNotice, button: "Open")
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
        case .settings(let location):
            session.settings.location = location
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
        let draft = session.drafts.chats.contains(placed.chat.id)
        let command = session.commands(of: placed)?.running(in: placed.chat.id)
            .map { CommandPanel<EmptyView>.oneLine($0.command) }
        if let mirror = placed.mirror {
            return RowMarks(
                device: session.ownerName(of: mirror), copy: true, reach: session.reach(owner: mirror.owner),
                row: session.device(mirror.owner)?.row, draft: draft, command: command)
        }
        guard let device = placed.place.deviceId.flatMap({ session.device($0) }) else {
            return RowMarks(draft: draft, command: command)
        }
        return RowMarks(device: device.name, reach: device.reach, row: device.row, draft: draft, command: command)
    }

}

/// What the sidebar shows, apart from where it comes from, so the gallery
/// shows the same sidebar from sample data.
struct SidebarModel {
    struct Project: Identifiable {
        let row: ProjectRow
        let chats: [PlacedChat]
        /// The chats whose device can't be reached now, by row. What they
        /// say may have passed since, so they count for nothing.
        var away: Set<String> = []
        var id: String { row.id }

        private var current: [ChatSummary] {
            chats.filter { !$0.chat.archived && $0.mirror == nil && !away.contains($0.id) }.map(\.chat)
        }

        private func count(_ state: DotState) -> Int {
            current.count { $0.dot == state }
        }
        var running: Int { count(.running) + count(.stuck) }
        var waiting: Int { count(.needsYou) }

        /// What a folded box shows at its icon: the most urgent status
        /// inside. The core decides, so every app shows the same.
        var status: ProjectStatus? {
            projectStatus(chats: current.map(\.signal))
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
        case settings(SettingsLocation)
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
    var newProject: () -> Void = {}
    var rename: (PlacedChat, String) -> Void = { _, _ in }
    var renameProject: (ProjectRow, String) -> Void = { _, _ in }
    var archive: (PlacedChat, Bool) -> Void = { _, _ in }
    var delete: (PlacedChat) -> Void = { _ in }
    var setGlyph: (PlacedChat, AitvarasGlyph) -> Void = { _, _ in }
    /// `nil` lets Aitvaras pick the project's icon.
    var setIcon: (ProjectRow, AitvarasGlyph?) -> Void = { _, _ in }
    /// Puts a project in the place of another.
    var moveProject: (_ project: String, _ target: String) -> Void = { _, _ in }
    /// Where a chat could move, and moving it there.
    var moveTargets: (PlacedChat) -> [(place: Place, name: String)] = { _ in [] }
    var move: (PlacedChat, Place) -> Void = { _, _ in }
    /// Cloud models may read the restricted chat again; asked before.
    var liftRestriction: (PlacedChat) -> Void = { _ in }
    var newSubchat: (PlacedChat) -> Void = { _ in }
    /// Stops the chat and all of its subchats.
    var review: (PlacedChat) -> Void = { _ in }
    var stopAll: (PlacedChat) -> Void = { _ in }
    /// Whether the chat may start without the user.
    var setStartsByItself: (PlacedChat, Bool) -> Void = { _, _ in }
    var continueHere: (MirroredChat) -> Void = { _ in }
    /// Opens the terminal of a command that runs in the chat.
    var openCommand: (PlacedChat) -> Void = { _ in }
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
    /// The parents whose subchats are folded away.
    let folded: FoldedChats
    @ViewBuilder let projectMenu: (ProjectRow, _ rename: @escaping () -> Void, _ chooseIcon: @escaping () -> Void) -> ProjectMenuItems

    @State var collapsed: Set<String> = []
    /// Projects showing all their chats.
    @State private var expanded: Set<String> = []
    @State private var expandedArchives: Set<String> = []
    /// The chat whose row is a text field.
    @State private var renaming: String?
    @State private var renamingProject: String?
    /// The chat whose glyph picker is open.
    @State private var choosingGlyph: String?
    /// The restricted chat the user is asked about.
    @State private var lifting: String?
    /// The project whose icon picker is open.
    @State private var choosingIcon: String?
    @State private var hovered: String?
    @State private var order = ProjectOrder()

    var body: some View {
        VStack(spacing: 0) {
            if !listOnly { header }
            projectList
            if listOnly, let notice = model.notice {
                NoticeLine(notice: notice) { actions.openNotice(notice) }
            }
        }
        .padding(.horizontal, AitvarasTokens.Space.sm)
        .padding(.top, listOnly ? AitvarasTokens.Space.sm : 0)
        .padding(.bottom, listOnly ? AitvarasTokens.Space.sm : 0)
        .onChange(of: renaming != nil || renamingProject != nil || choosingGlyph != nil || choosingIcon != nil || lifting != nil) { _, busy in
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
            LazyVStack(spacing: AitvarasTokens.Space.sm) {
                ForEach(model.projects) { project in
                    box { folder(project) }
                        .modifier(ProjectDropPlace(
                            project: project.id, projects: model.projects.map(\.id), order: $order, move: actions.moveProject))
                }
                if !model.unfiledChats.isEmpty {
                    box {
                        Text("Chats without a project")
                            .fontWeight(AitvarasTokens.FontWeight.semibold)
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            .frame(
                                maxWidth: .infinity, minHeight: AitvarasTokens.Layout.rowHeight, alignment: .leading)
                            .padding(.leading, ProjectBox.indent)
                            .accessibilityAddTraits(.isHeader)
                        ForEach(ChatNode.tree(model.unfiledChats), content: nodeRows)
                    }
                }
                if listOnly { quietRow("New project", action: actions.newProject) }
            }
        }
        .scrollIndicators(.never)
    }

    // MARK: Projects

    private func box(@ViewBuilder _ rows: () -> some View) -> some View {
        VStack(spacing: AitvarasTokens.Space.xxs) { rows() }
            .padding(ProjectBox.inset)
            .background(
                AitvarasTokens.Color.Surface.sidebarBox, in: .rect(cornerRadius: ProjectBox.radius, style: .continuous))
            .environment(\.nestedRadius, AitvarasTokens.Radius.sm)
    }

    @ViewBuilder
    private func folder(_ project: SidebarModel.Project) -> some View {
        let open = !collapsed.contains(project.id)
        folderHead(project, open: open)
        if open {
            let active = ChatNode.tree(project.chats.filter { !$0.chat.archived })
            let all = expanded.contains(project.id)
            let shown = ChatNode.visible(active, showAll: all, selected: model.selection)
            ForEach(shown, content: nodeRows)
            if active.count > SidebarView.recentChats {
                quietRow(all ? "Show less" : "Show more") { toggle(project.id, in: &expanded) }
            }
            let archived = project.chats.filter(\.chat.archived)
            if !archived.isEmpty {
                let archiveOpen = expandedArchives.contains(project.id)
                quietRow("Archived (\(archived.count))", open: archiveOpen) {
                    toggle(project.id, in: &expandedArchives)
                }
                ForEach(archiveOpen ? archived : archived.filter { $0.selection == model.selection }) { chatRow($0) }
            }
        }
    }

    private func menu(_ project: ProjectRow) -> some View {
        projectMenu(project) { renamingProject = project.id } _: { choosingIcon = project.id }
    }

    @ViewBuilder
    private func folderHead(_ project: SidebarModel.Project, open: Bool) -> some View {
        if renamingProject == project.id {
            InlineName("Name", text: project.row.name) {
                renamingProject = nil
                actions.renameProject(project.row, $0)
            } cancel: {
                renamingProject = nil
            }
        } else {
            folderButton(project, open: open)
        }
    }

    private func folderButton(_ project: SidebarModel.Project, open: Bool) -> some View {
        let row = project.row
        let hovering = hovered == project.id
        let status = open ? nil : project.status
        return Button { toggle(project.id, in: &collapsed) } label: {
            HStack(spacing: AitvarasTokens.Space.s) {
                GlyphIcon(row.icon, state: DotState(status?.kind), label: status?.text)
                Text(row.name).fontWeight(AitvarasTokens.FontWeight.semibold)
                ActiveCount(running: project.running, waiting: project.waiting)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right")
                    .font(.system(size: 10, weight: AitvarasTokens.FontWeight.semibold))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .frame(width: 14)
                    .opacity(hovering ? 0 : 1)
            }
        }
        .buttonStyle(SidebarRowStyle(
            selected: model.selection == .newChat(project: row.id) || model.selection == .project(row.id),
            trailing: hovering ? 76 : AitvarasTokens.Space.sm))
        .overlay(alignment: .trailing) {
            // Always there for the keyboard and VoiceOver, seen on hover.
            HStack(spacing: 0) {
                Menu { menu(row) } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.button)
                    .menuIndicator(.hidden)
                    .help("Project options")
                    .accessibilityLabel("Options for \(row.name)")
                Button { actions.select(.project(row.id)) } label: { Image(systemName: AitvarasGlyph.gear.sfSymbol) }
                    .help("Project settings")
                    .accessibilityLabel("Settings of \(row.name)")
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
        .modifier(ProjectDrag(project: row, order: $order))
        .contextMenu { menu(row) }
        .popover(isPresented: Binding(
            get: { choosingIcon == project.id }, set: { if !$0 { choosingIcon = nil } }
        ), arrowEdge: .trailing) {
            ProjectIconPicker(project: row) { icon in
                actions.setIcon(row, icon)
                choosingIcon = nil
            }
            .pickerSurface()
        }
        .accessibilityValue(open ? "Expanded" : "Collapsed")
        .accessibilityAddTraits(.isHeader)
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
        .buttonStyle(SidebarRowStyle(leading: ProjectBox.indent))
        .accessibilityValue(open.map { $0 ? "Expanded" : "Collapsed" } ?? "")
    }

    private func toggle(_ id: String, in set: inout Set<String>) {
        if set.remove(id) == nil { set.insert(id) }
    }

    // MARK: Chats

    @ViewBuilder
    private func nodeRows(_ node: ChatNode) -> some View {
        chatRow(node.chat, node: node)
        if !folded.contains(node.chat.chat.id) {
            ForEach(node.subchats) { chatRow($0, indent: ProjectBox.subchatIndent) }
        }
    }

    /// Folds and opens a parent's subchats; their number shows while folded.
    private func subchatFold(_ node: ChatNode) -> some View {
        let id = node.chat.chat.id
        let closed = folded.contains(id)
        return Button { folded.toggle(id) } label: {
            HStack(spacing: AitvarasTokens.Space.xxs) {
                if closed {
                    Text("\(node.subchats.count)")
                        .font(.system(size: AitvarasTokens.Text.caption))
                        .monospacedDigit()
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                    .rotationEffect(.degrees(closed ? 0 : 90))
                    .frame(width: AitvarasTokens.Icon.frameSm)
            }
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .frame(width: ProjectBox.foldWidth, height: AitvarasTokens.Layout.rowHeight, alignment: .trailing)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.trailing, AitvarasTokens.Space.sm)
        .help(closed ? "Show its subchats" : "Fold its subchats")
        .accessibilityLabel(node.subchats.count == 1 ? "1 subchat" : "\(node.subchats.count) subchats")
        .accessibilityValue(closed ? "Collapsed" : "Expanded")
    }

    @ViewBuilder
    private func chatRow(
        _ placed: PlacedChat, node: ChatNode? = nil, indent: CGFloat = ProjectBox.indent
    ) -> some View {
        if renaming == placed.id {
            InlineName("Title", text: placed.chat.title) {
                renaming = nil
                actions.rename(placed, $0)
            } cancel: {
                renaming = nil
            }
            .padding(.leading, indent)
        } else {
            let selected = placed.selection == model.selection
            let marks = model.marks(placed)
            let hasSubchats = node?.subchats.isEmpty == false
            // Folded, the row speaks for its subchats too.
            let status = hasSubchats && folded.contains(placed.chat.id)
                ? node?.status(away: Set((node?.subchats ?? []).filter { model.marks($0).away }.map(\.id))) : nil
            let dot = status.map { DotState($0.kind) } ?? placed.chat.dot
            Button { actions.select(placed.selection) } label: {
                ChatRowLabel(placed: placed, marks: marks, now: model.now, status: status, showsCommand: false)
            }
            .buttonStyle(SidebarRowStyle(
                selected: selected, needsYou: dot == .needsYou, leading: indent,
                trailing: AitvarasTokens.Space.sm + (hasSubchats ? ProjectBox.foldWidth : 0)
                    + (marks.command == nil ? 0 : CommandMark.width)))
            .overlay(alignment: .trailing) {
                HStack(spacing: 0) {
                    if let command = marks.command {
                        CommandMark(command: command) { actions.openCommand(placed) }
                            .padding(.trailing, hasSubchats ? 0 : AitvarasTokens.Space.sm)
                    }
                    if hasSubchats, let node { subchatFold(node) }
                }
            }
            .help(status?.text ?? help(placed, marks))
            .accessibilityAddTraits(selected ? .isSelected : [])
            .contextMenu { chatMenu(placed, node: node) }
            .popover(isPresented: Binding(
                get: { choosingGlyph == placed.id }, set: { if !$0 { choosingGlyph = nil } }
            ), arrowEdge: .trailing) {
                GlyphPicker(selected: AitvarasGlyph(rawValue: placed.chat.glyph)) { glyph in
                    actions.setGlyph(placed, glyph)
                    choosingGlyph = nil
                }
                .pickerSurface()
            }
            .restrictedQuestion(
                isPresented: Binding(get: { lifting == placed.id }, set: { if !$0, lifting == placed.id { lifting = nil } }),
                canLift: RestrictedChat.canLift(placed.chat)
            ) { actions.liftRestriction(placed) }
        }
    }

    private func help(_ placed: PlacedChat, _ marks: RowMarks) -> String {
        marks.help(title: placed.chat.title)
    }

    @ViewBuilder
    private func chatMenu(_ placed: PlacedChat, node: ChatNode?) -> some View {
        let chat = placed.chat
        if let mirror = placed.mirror {
            // Its device refuses that while it is online, also when it
            // doesn't allow this Mac: the copy's bar leads to Allow… then.
            Button("Continue Here", systemImage: "arrow.turn.down.right") { actions.continueHere(mirror) }
                .disabled(
                    !model.projects.contains { $0.id == placed.chat.projectId } || model.marks(placed).notAllowed)
            Divider()
            // The dialog says that its device has to be back for that.
            Button("Delete…", systemImage: "trash", role: .destructive) { actions.delete(placed) }
        } else {
            let busy = [.running, .needsYou, .moving].contains(chat.state)
            if chat.parent == nil, !chat.archived {
                Button("New Subchat", systemImage: "square.and.pencil") { actions.newSubchat(placed) }
                    .disabled(chat.state == .moving)
                Button("Review This", systemImage: "checklist") { actions.review(placed) }
                    .disabled(busy)
                if node?.runs == true {
                    Button("Stop All", systemImage: "stop.fill") { actions.stopAll(placed) }
                }
                Divider()
            }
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
                .disabled(!chat.canMove)
            }
            if chat.restricted {
                Button("Allow Cloud Models…", systemImage: "lock.open") { lifting = placed.id }
                    .disabled(!RestrictedChat.canLift(chat))
            }
            if !chat.archived {
                Toggle("Don't Start by Itself", systemImage: "pause.circle", isOn: Binding(
                    get: { chat.automationPaused }, set: { actions.setStartsByItself(placed, !$0) }))
                    .disabled(busy)
            }
            Button(chat.archived ? "Unarchive" : "Archive", systemImage: chat.archived ? "tray.and.arrow.up" : "archivebox") {
                actions.archive(placed, !chat.archived)
            }
            .disabled(busy)
            Divider()
            Button("Delete…", systemImage: "trash", role: .destructive) { actions.delete(placed) }
                .disabled(chat.state == .moving)
        }
    }
}

/// The sidebar's last line: the other pages, on every page. The open one,
/// pressed again, leads back to the chats.
struct SidebarBottomRow: View {
    let model: SidebarModel
    let actions: SidebarActions
    let appearance: Appearance
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.s) {
            if let notice = model.notice {
                NoticeLine(notice: notice) { actions.openNotice(notice) }
            }
            AitvarasTokens.Color.Line.separator.frame(height: 1)
            HStack(spacing: AitvarasTokens.Space.xxs) {
                icon("book", "Memory", on: model.selection == .memory) { actions.select(.memory) }
                icon("waveform.path.ecg", model.waiting > 0 ? "Activity: \(model.waiting) waiting" : "Activity",
                     count: model.waiting, on: model.selection == .activity) { actions.select(.activity) }
                Spacer()
                icon(scheme == .dark ? "sun.max" : "moon", "Switch appearance (⇧⌘L)") {
                    appearance.switchMode(from: scheme == .dark)
                }
                icon("folder.badge.plus", "New project", on: model.selection == .newProject, action: actions.newProject)
                icon(AitvarasGlyph.gear.sfSymbol, "Settings (⌘,)", on: model.selection.isSettings) {
                    actions.select(.settings)
                }
            }
        }
        .padding(.top, AitvarasTokens.Space.xs)
        .padding([.horizontal, .bottom], AitvarasTokens.Space.sm)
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

private struct NoticeLine: View {
    let notice: SidebarNotice
    let open: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Text(notice.text)
                .font(.aitvaras(.footnote))
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 0)
            Button(notice.button, action: open)
                .buttonStyle(.aitvaras(.secondary, size: .sm))
        }
        .padding(.leading, AitvarasTokens.Space.sm)
        .transition(.opacity)
    }
}

/// What a project's "…" and its context menu offer.
private struct ProjectMenu: View {
    let project: ProjectRow
    let session: AppSession
    let rename: () -> Void
    let chooseIcon: () -> Void
    let delete: () -> Void

    var body: some View {
        Group {
            Button("New Chat", systemImage: "square.and.pencil") { session.select(.newChat(project: project.id)) }
            if !project.isGeneral { Button("Rename", systemImage: "pencil", action: rename) }
            Button("Choose Icon…", systemImage: project.icon.sfSymbol, action: chooseIcon)
            Button("Project Settings…", systemImage: AitvarasGlyph.gear.sfSymbol) { session.select(.project(project.id)) }
            if let folder = project.folder {
                Button("Show in Finder", systemImage: "magnifyingglass") {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                }
            }
            if !project.isGeneral {
                Divider()
                let places = ProjectOrder.neighbors(of: project.id, in: session.projects.rows)
                Button("Move Up", systemImage: "arrow.up") { places.up.map { session.moveProject(project.id, to: $0) } }
                    .disabled(places.up == nil)
                Button("Move Down", systemImage: "arrow.down") { places.down.map { session.moveProject(project.id, to: $0) } }
                    .disabled(places.down == nil)
                Divider()
                Button("Delete Project…", systemImage: "trash", role: .destructive, action: delete)
            }
        }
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

extension ChatSummary {
    /// During a turn too: the move then waits until it has ended. A card
    /// has to be answered first.
    var canMove: Bool { state != .needsYou && state != .moving }

    /// Has a composer, so files can be dropped too.
    var takesMessages: Bool { !archived && state != .moving }
}
