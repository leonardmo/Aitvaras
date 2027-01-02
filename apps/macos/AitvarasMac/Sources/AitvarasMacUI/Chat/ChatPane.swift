import AitvarasCore
import AitvarasTokens
import AppKit
import QuickLook
import SwiftUI
import UniformTypeIdentifiers

/// A chat: header, transcript, and the composer. For a new chat the
/// transcript is empty and the composer offers the agent; the first Send
/// creates the chat.
struct ChatPane: View {
    let session: AppSession
    /// The room below the header, and what the composer takes of it.
    @State private var paneHeight: CGFloat = 0
    @State private var barHeight: CGFloat = 0
    @State private var dropping = false

    /// Files can be dropped while the composer is there.
    private var takesFiles: Bool { openMirror == nil && !projectUnavailable && summary?.takesMessages != false }

    private var projectUnavailable: Bool {
        guard session.projects.hasLoaded, let summary else { return false }
        return !session.projects.rows.contains { $0.id == summary.projectId }
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            if !displaysChanges, session.find.focusRequest > 0 {
                ChatFindBar(finder: session.find)
            }
            if let summary, let worktree = summary.worktree, worktree.gone, openMirror == nil, !projectUnavailable,
               let chat = session.openChat {
                GitBar(text: "This chat's worktree is gone. Its branch \(worktree.branch) is still there.") {
                    Button("Recreate from Branch") { session.recreateWorktree(of: chat.id, on: chat.place) }
                        .buttonStyle(.aitvaras(.primary))
                }
            }
            WithTerminal(commands: terminal?.commands, chat: terminal?.chat) {
                if displaysChanges, let changes = session.changes {
                    ZStack(alignment: .top) {
                        ChangesPane(model: changes, session: session)
                            .task(id: summary?.state) { await changes.refresh() }
                            .opacity(session.waiting.view.shown == nil ? 1 : WaitingOverlay.behind)
                        WaitingOverlay(session: session)
                    }
                } else {
                    chatArea
                }
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
        .quickLookPreview(Binding(
            get: { session.attachmentPreview },
            set: { session.attachmentPreview = $0 }
        ))
        .onChange(of: session.find.focusRequest) {
            if session.find.focusRequest > 0 { session.showsChanges = false }
        }
    }

    /// The open chat's commands, on the device that runs it. A copy starts
    /// none, but keeps the panel of what its device ran when it went away.
    private var terminal: (commands: Commands, chat: String)? {
        let place = openMirror.map { Place.device($0.owner) } ?? session.openChat?.place
        guard let id = openMirror?.chat.id ?? session.openChat?.id, let place,
              let commands = session.commands(on: place) else { return nil }
        return (commands, id)
    }

    private var displaysChanges: Bool { hasChanges && session.showsChanges }

    /// Git projects' chats have a Changes view, on whichever device they run.
    private var hasChanges: Bool {
        guard openMirror == nil, session.openChat != nil, let summary else { return false }
        return session.projects.rows.first { $0.id == summary.projectId }?.storage == .git
    }

    /// A new chat may need a local model to start at all. Looked for here and
    /// not in the composer, which isn't there while nothing can run.
    private var seeksLocalModels: Bool {
        guard case .newChat = session.selection else { return false }
        return session.onlyLocalModels(on: .mac)
    }

    private var chatArea: some View {
        ZStack(alignment: .bottom) {
                if let chat = session.openChat {
                    // Keyed by the object, not the chat's ID: a chat and its
                    // copy share the ID but not the transcript view.
                    TranscriptArea(session: session, chat: chat, bottomInset: barHeight, showsCards: !projectUnavailable,
                        project: summary?.projectId)
                        .id(ObjectIdentifier(chat))
                        .opacity(session.waiting.view.shown == nil ? 1 : WaitingOverlay.behind)
                } else {
                    emptyTranscript.padding(.bottom, barHeight)
                        .opacity(session.waiting.view.shown == nil ? 1 : WaitingOverlay.behind)
                }
                WaitingOverlay(session: session).padding(.bottom, barHeight)
                bottomBar
                    // No half lines of text in the gap below it.
                    .background(alignment: .bottom) {
                        LinearGradient(
                            stops: [
                                .init(color: AitvarasTokens.Color.Surface.content.opacity(0), location: 0),
                                .init(color: AitvarasTokens.Color.Surface.content, location: 0.5),
                            ], startPoint: .top, endPoint: .bottom)
                            .frame(height: 2 * AitvarasTokens.Space.s2xl)
                            .allowsHitTesting(false)
                    }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { barHeight = $0 }
            }
            .frame(maxHeight: .infinity)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { paneHeight = $0 }
            .task(id: seeksLocalModels) {
                if seeksLocalModels { await session.watchModelServers(on: .mac) }
            }
            .overlay { if dropping { DropToAttach() } }
            .onDrop(of: [.fileURL, .image], isTargeted: Binding(
                get: { dropping }, set: { dropping = $0 && takesFiles })
            ) { providers in
                guard takesFiles else { return false }
                Self.attach(providers, to: session.draft, in: session)
                return true
            }
    }

    /// Files, or pictures without a file (dragged from some apps).
    private static func attach(_ providers: [NSItemProvider], to draft: Draft, in session: AppSession) {
        for provider in providers {
            if provider.canLoadObject(ofClass: URL.self) {
                _ = provider.loadObject(ofClass: URL.self) { url, _ in
                    guard let url, url.isFileURL else { return }
                    Task { @MainActor in session.attach(files: [url], to: draft) }
                }
            } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                provider.loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, _ in
                    guard let data,
                          let png = NSBitmapImageRep(data: data)?.representation(using: .png, properties: [:])
                    else { return }
                    Task { @MainActor in session.attach(picture: png, to: draft) }
                }
            }
        }
    }

    /// The project of the new chat shown, General included.
    private var newChatProject: String? {
        if case .newChat(let project) = session.selection { project ?? session.generalProjectId } else { nil }
    }

    /// The device that needs an agent before this chat can go on (P2).
    private var missingAgent: Place? {
        if let chat = session.openChat {
            let local = session.summary(of: chat.id, on: chat.place)?.agent == .pi
            return !local && session.needsAgent(on: chat.place) ? chat.place : nil
        }
        // A subchat starts where its parent runs.
        if case .newSubchat(_, let place) = session.selection {
            return session.draft.pick.choice?.agent != .pi && session.needsAgent(on: place) ? place : nil
        }
        // A local model picked before waits for its server, which the chip says.
        guard case .newChat(let project) = session.selection, session.draft.pick.choice?.agent != .pi,
              session.needsAgent(for: project)
        else { return nil }
        return session.defaultPlace(for: project)
    }

    /// The composer, or what stands in for it.
    @ViewBuilder private var bottomBar: some View {
        if projectUnavailable {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
                KeptMessages(session: session)
                Text("This project is unavailable. You can still read this chat.")
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .composerBar()
        } else if let mirror = openMirror {
            MirrorBar(session: session, mirror: mirror)
        } else if summary?.archived == true, let chat = session.openChat {
            ArchivedBar(session: session, keptWorktree: session.keptWorktrees[chat.id]) {
                session.setArchived(false, for: chat.id, on: chat.place)
            } removeWorktree: {
                session.removeWorktree(of: chat.id)
            }
        } else if summary?.state == .moving {
            MovingBar(session: session)
        } else if let place = missingAgent {
            StartBar(text: "Add an agent to start chatting.", symbol: "sparkles", button: "Add Agent…") {
                session.showAddAgent(on: place)
            }
        } else if let project = newChatProject, session.needsFolder(project) {
            StartBar(text: "Choose the folder agents work in.", symbol: "folder", button: "Choose a Folder…") {
                session.chooseFolder(for: project, on: session.defaultPlace(for: project))
            }
        } else {
            Composer(session: session, paneHeight: paneHeight, barHeight: barHeight)
        }
    }

    /// The open chat when it's a read-only copy of another device's.
    private var openMirror: MirroredChat? {
        guard case .mirror(let id) = session.selection else { return nil }
        return session.mirror(id)
    }

    private var summary: ChatSummary? {
        if let mirror = openMirror { return mirror.chat }
        guard let chat = session.openChat else { return nil }
        return session.summary(of: chat.id, on: chat.place)
    }

    private var projectName: String {
        let id: String? = switch session.selection {
        case .newChat(let project): project ?? session.generalProjectId
        case .chat, .mirror: summary?.projectId
        case .newSubchat: session.newSubchatParent?.chat.projectId
        case .activity, .memory, .devices, .settings, .project, .newProject: nil
        }
        return session.projects.rows.first { $0.id == id }?.name ?? (projectUnavailable ? "Unavailable project" : "General")
    }

    /// The device that built the summary: this Mac for a mirror (its copy
    /// is kept here), else where the open chat runs.
    private var summaryPlace: Place {
        if openMirror != nil { return .mac }
        return session.openChat?.place ?? .mac
    }

    /// ", on <device>" for a chat a paired device runs.
    private var whereSuffix: String {
        if let mirror = openMirror { return ", on \(session.ownerName(of: mirror))" }
        guard let place = session.openChat?.place, place != .mac else { return "" }
        return ", on \(session.name(of: place))"
    }

    /// Not in a copy, and not while the chat moves.
    private var renameOpenChat: ((String) -> Void)? {
        guard openMirror == nil, let chat = session.openChat, let summary, summary.state != .moving else { return nil }
        return { session.rename(chat.id, on: chat.place, title: $0) }
    }

    private var header: some View {
        PaneHeader {
            if let summary {
                GlyphIcon(name: summary.glyph, state: summary.dot)
                ChatTitle(title: summary.title, detail: "\(projectName)\(whereSuffix)", rename: renameOpenChat)
                    // A name being typed belongs to one chat.
                    .id(session.openChat.map(ObjectIdentifier.init))
                if !projectUnavailable { projectSettings(summary.projectId) }
                if let worktree = summary.worktree, !worktree.gone {
                    Chip(text: worktree.branch, symbol: "arrow.triangle.branch", small: true)
                        .help("Own worktree: \(worktree.path)")
                }
                if let parent = summary.parent { ParentLink(session: session, parent: parent) }
                ChatLinks(session: session, summary: summary, place: summaryPlace)
                Spacer()
                if summary.restricted {
                    RestrictedBadge(
                        canLift: RestrictedChat.canLift(summary),
                        lift: session.liftOpenChat)
                        // A question asked in one chat never changes another.
                        .id(summary.id)
                }
                if !summary.sandboxed {
                    UnsandboxedBadge(endsWithTurn: summary.sandboxNext == true)
                }
                if hasChanges {
                    let view = Binding(
                        get: { session.showsChanges },
                        set: { session.showsChanges = $0 })
                    SegmentedControl(label: "View", options: [(false, "Chat"), (true, "Changes")], selection: view)
                        .fixedSize()
                        .help("⌘⇧C")
                        .background {
                            Button("Switch View") { view.wrappedValue.toggle() }
                                .keyboardShortcut("c", modifiers: [.command, .shift])
                                .hidden()
                        }
                }
            } else if case .newSubchat(let parent, _) = session.selection {
                PaneTitle(title: "New subchat", detail: projectName)
                ParentLink(session: session, parent: parent)
                Spacer()
            } else {
                PaneTitle(title: "New chat", detail: projectName)
                Spacer()
                if let project = newChatProject { projectSettings(project) }
            }
        }
    }

    private func projectSettings(_ project: String) -> some View {
        Button { session.select(.project(project)) } label: {
            Image(systemName: AitvarasGlyph.gear.sfSymbol).font(.aitvaras(.body))
        }
        .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
        .help("Settings of \(projectName)")
        .accessibilityLabel("Settings of \(projectName)")
    }

    private var emptyTranscript: some View {
        Group {
            if projectUnavailable {
                EmptyState(title: "No messages", look: .gray)
            } else if missingAgent != nil {
                EmptyState(title: "Add an agent to start chatting.")
            } else if case .newSubchat = session.selection {
                EmptyState(title: "What should the subchat do?")
            } else {
                EmptyState(title: "What should happen in \(projectName)?")
            }
        }
    }
}

/// "in Fix flaky sync test": the way from a subchat to its parent.
struct ParentLink: View {
    let session: AppSession
    let parent: String

    var body: some View {
        if let found = session.find(chat: parent) {
            Button { session.select(found.selection) } label: { Text("in \(found.chat.title)") }
                .buttonStyle(.aitvaras(.plain, size: .sm))
                .font(.system(size: AitvarasTokens.Text.footnote))
                .lineLimit(1)
                .help("Open the parent chat")
        }
    }
}

/// "Continued from" and "Continued as" links between a chat continued
/// from a copy and its original; each opens the other where it can.
private struct ChatLinks: View {
    let session: AppSession
    let summary: ChatSummary
    let place: Place

    var body: some View {
        if let from = summary.continuedFrom {
            link(from, label: "Continued from", icon: "arrow.uturn.backward")
        }
        ForEach(summary.continuedAs, id: \.self) { to in
            link(to, label: "Continued as", icon: "arrow.turn.down.right")
        }
    }

    @ViewBuilder
    private func link(_ link: ChatLink, label: String, icon: String) -> some View {
        if let (selection, target) = session.open(link, from: place) {
            Button {
                session.select(selection)
            } label: {
                Label("\(label) \(target.title)", systemImage: icon)
            }
            .buttonStyle(.aitvaras(.plain, size: .sm))
            .font(.system(size: AitvarasTokens.Text.footnote))
            .lineLimit(1)
            .help("Open the linked chat")
        } else {
            Label(label == "Continued from" ? "Continued from another chat" : "Continued in another chat",
                  systemImage: icon)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                .lineLimit(1)
                .help("Not on this Mac")
        }
    }
}

/// In place of the composer for another device's chat read from the copy
/// kept here: whose it is, and Continue Here while that device is away.
private struct MirrorBar: View {
    let session: AppSession
    let mirror: MirroredChat
    @State private var continuing = false

    private var owner: String { session.ownerName(of: mirror) }
    private var reach: DeviceReach { session.reach(owner: mirror.owner) }
    private var online: Bool { reach == .current }
    private var status: String {
        guard let row = session.device(mirror.owner)?.row else { return "A copy. \(owner) is offline." }
        // An offline device's row may only know its ID.
        return row.named(owner).copyNote(reach)
    }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "doc.on.doc")
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            Text(status)
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .lineLimit(1)
            Spacer()
            if reach == .notAllowed {
                // Neither opening it there nor continuing here works until
                // that device says yes: the button leads to its switch.
                Button("Allow…") { session.showDevice(.device(mirror.owner)) }
                    .buttonStyle(.aitvaras(.primary))
            } else if online, session.summary(of: mirror.chat.id, on: .device(mirror.owner)) != nil {
                Button("Open on \(owner)") {
                    session.select(.chat(mirror.chat.id, on: .device(mirror.owner)))
                }
                .buttonStyle(.aitvaras(.primary))
            } else {
                Button {
                    continuing = true
                    Task {
                        await session.continueHere(mirror)
                        continuing = false
                    }
                } label: {
                    if continuing {
                        // It first asks the owner, which can take a moment
                        // to time out when it's away.
                        ProgressView().controlSize(.small)
                    } else {
                        Label("Continue Here", systemImage: "arrow.turn.down.right")
                    }
                }
                .buttonStyle(.aitvaras(.primary))
                .disabled(continuing)
                .help("A new chat here from this copy. The original stays on \(owner).")
            }
        }
        .composerBar()
    }
}

/// In place of the composer while something is missing first: what, and
/// the one button that leads there.
struct StartBar: View {
    let text: String
    let symbol: String
    let button: String
    let action: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: symbol)
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            Text(text).font(.aitvaras(.body))
            Spacer()
            Button(button, action: action)
                .buttonStyle(.aitvaras(.primary))
        }
        .composerBar()
    }
}

/// In place of the composer while the chat goes to another device
/// (moving-and-folders.md): it takes no messages then.
struct MovingBar: View {
    let session: AppSession

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            KeptMessages(session: session)
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: "arrow.left.arrow.right")
                    .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                Text("Moving to another device…")
                    .font(.system(size: AitvarasTokens.Text.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Spacer()
            }
        }
        .composerBar()
    }
}

/// In place of the composer for an archived chat.
private struct ArchivedBar: View {
    let session: AppSession
    /// Why its worktree stayed, when archiving couldn't remove it.
    let keptWorktree: String?
    let unarchive: () -> Void
    let removeWorktree: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            KeptMessages(session: session, archived: true)
            line
        }
        .composerBar()
    }

    private var line: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "archivebox")
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            VStack(alignment: .leading, spacing: 2) {
                Text(keptWorktree == nil ? "This chat is archived." : "This chat is archived. Its worktree stays for now.")
                if let keptWorktree {
                    // The core's question, which the button answers.
                    Text(keptWorktree)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .font(.system(size: AitvarasTokens.Text.body))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            Spacer()
            if keptWorktree != nil {
                Button("Remove Worktree", action: removeWorktree)
                    .buttonStyle(.aitvaras(.destructive))
                    .help("The branch stays. Files only the folder has are lost.")
            }
            Button("Unarchive", action: unarchive)
                .buttonStyle(.aitvaras(.secondary))
        }
    }
}

extension View {
    /// The glass panel where the composer is, as wide as it.
    fileprivate func composerBar() -> some View {
        padding(AitvarasTokens.Space.md)
            .glassPanel()
            .composerPlace()
    }

    fileprivate func composerPlace() -> some View {
        frame(maxWidth: RowLayout.columnMax)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.bottom, AitvarasTokens.Space.lg)
            .padding(.top, AitvarasTokens.Space.sm)
            .frame(maxWidth: .infinity)
    }
}

/// The transcript list with "Jump to latest" while scrolled back.
private struct TranscriptArea: View {
    let session: AppSession
    let chat: OpenChat
    let bottomInset: CGFloat
    let showsCards: Bool
    let project: String?
    /// Servers the project's `.mcp.json` lists, while the user hasn't
    /// answered that offer.
    @State private var offered: [String] = []
    @State private var outdated: OutdatedAgent?

    /// What says that the chat's CLI is outdated can have changed.
    private struct OutdatedAsk: Equatable {
        var agent: ChatAgent?
        var there: Bool
        var here: AgentsView?
        var programs: [AgentProgram]?
        /// What any device offers counts: a newer model comes from there.
        var reported: [UInt32]
    }

    private var outdatedAsk: OutdatedAsk {
        let device = chat.place.deviceId.map { session.device($0) }
        return OutdatedAsk(
            agent: session.summary(of: chat.id, on: chat.place)?.agent,
            there: !chat.isMirror && (device.map { $0?.isCurrent == true } ?? true),
            here: session.agents, programs: device??.details?.programs,
            reported: session.devices.map(\.row.agentsReported))
    }

    private var follow: TranscriptFollowState { chat.transcript.state }

    /// The device the rows come from; `nil` for this Mac's chats and copies.
    private var device: PairedDevice? { chat.isMirror ? nil : chat.place.deviceId.flatMap(session.device) }

    private var loadingText: String { device.map { $0.row.loading($0.reach, chat: chat.id) } ?? "Opening the chat…" }

    /// Cards that aren't rows of the transcript. A copy of another device's
    /// chat has none.
    private var cards: ChatCards? {
        guard showsCards, !chat.isMirror else { return nil }
        let live = follow.live
        let subchats = live.workers.filter { $0.creator == chat.id }
        let approvals = session.allApprovals.filter { $0.place == chat.place && $0.card.chat == chat.id }
        let signIns = chat.place == .mac ? project.map(session.settings.endedSignIns) ?? [] : []
        let passedOn = SubchatCard.waiting(in: session.openSubchats.filter { session.mayAnswer(on: $0.place) })
        guard !subchats.isEmpty || !live.proposals.isEmpty || !signIns.isEmpty || !approvals.isEmpty || !offered.isEmpty
            || !passedOn.isEmpty || outdated != nil || live.review != nil || !live.suggestions.isEmpty
        else { return nil }
        return ChatCards(
            session: session, chat: chat, subchats: subchats, proposals: live.proposals, signIns: signIns,
            approvals: approvals, offered: offered, answerOffer: answerOffer, fromSubchats: passedOn,
            outdated: outdated, answerOutdated: answerOutdated, suggestions: live.suggestions, review: live.review,
            answerReview: answerReview)
    }

    private func answerReview(_ action: ReviewWords.Action) async {
        switch action {
        case .open: follow.live.review?.chat.map(session.openChat(id:))
        case .dismiss: await session.turn(.dismissReview)
        case .fix: await session.turn(.fixReview)
        case .again: await session.turn(.startReview)
        }
    }

    private func answerOutdated(_ card: OutdatedAgent, opens: Bool) {
        let (target, agent) = (chat.target, outdatedAsk.agent)
        if opens { session.showDevice(chat.place) }
        guard !card.stays, let agent else { return }
        outdated = nil
        Task { try? await target.hideOutdated(agent, version: card.version) }
    }

    private func answerOffer(_ review: Bool) async throws {
        try await chat.target.answerListedServers(chat: chat.id, review: review)
        offered = []
    }

    var body: some View {
        ZStack(alignment: .bottom) {
            TranscriptListView(controller: chat.transcript, bottomInset: bottomInset, cards: cards)
                .padding(.top, AitvarasTokens.Space.sm)
            if !follow.hasLoaded {
                LoadingChat(
                    text: loadingText,
                    comes: device.map { $0.isCurrent && !$0.row.unreadChats.contains(chat.id) || $0.row.link == .connecting } ?? true)
                    .padding(.bottom, bottomInset)
            }
            if !follow.isFollowing {
                JumpToLatest(newer: follow.newer) { chat.transcript.jumpToLatest() }
                    .padding(AitvarasTokens.Space.lg)
                    .padding(.bottom, bottomInset)
                    .transition(.opacity)
            }
        }
        .animation(Motion.allowsMovement ? AitvarasTokens.Spring.snappy : .linear(duration: AitvarasTokens.Duration.fast), value: follow.isFollowing)
        .task(id: device?.isCurrent) {
            guard !chat.isMirror, device?.isCurrent != false else { return offered = [] }
            // A file that can't be read is no offer.
            let listed = (try? await chat.target.listedServers(chat: chat.id)) ?? []
            if !Task.isCancelled { offered = listed }
        }
        .task(id: outdatedAsk) {
            let ask = outdatedAsk
            guard ask.there, let agent = ask.agent, agent != .pi else { return outdated = nil }
            let card = (try? await chat.target.outdated(agent)) ?? nil
            if !Task.isCancelled { outdated = card }
        }
    }
}

/// Where the first rows come (transcript-and-cards.md, "While a chat loads").
/// A chat that is there at once shows nothing of it.
struct LoadingChat: View {
    let text: String
    /// The rows are on their way, so the bar runs.
    let comes: Bool
    var after: Duration = .milliseconds(500)
    @State private var slow = false

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.md) {
            if slow {
                Text(text)
                    .font(.aitvaras(.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .multilineTextAlignment(.center)
                if comes {
                    FlowingGradient(moves: Motion.allowsMovement)
                        .frame(width: LaunchWindowContent.width / 2, height: AitvarasTokens.Space.xs)
                        .clipShape(.capsule)
                        .accessibilityHidden(true)
                }
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            try? await Task.sleep(for: after)
            if !Task.isCancelled { slow = true }
        }
    }
}

struct TranscriptListView: NSViewRepresentable {
    let controller: TranscriptListController
    var bottomInset: CGFloat = 0
    var cards: ChatCards?

    func makeNSView(context: Context) -> NSScrollView { controller.scrollView }
    func updateNSView(_ view: NSScrollView, context: Context) {
        controller.bottomInset = bottomInset
        controller.setFooter(cards.map { AnyView($0) }, cards: cards?.count ?? 0)
    }
}

/// The message field, the agent for a new chat, and Send or Stop.
struct Composer: View {
    let session: AppSession
    /// The room the transcript and the composer share, and the composer's
    /// part of it.
    let paneHeight: CGFloat
    let barHeight: CGFloat
    /// The device the open chat is about to move to (the Move sheet).
    @State private var moving: Place?
    @State private var requestingCompaction = false
    /// A change into or out of Full access the core keeps until the turn
    /// has ended (DS9). The core holds it, so it survives leaving the chat.
    @State private var settingMode = false
    /// The open chat whose model changed during a turn: it applies next.
    @State private var pendingModel: String?
    @State private var showingUsage = false
    @State private var showingContext = false
    /// "Work in a worktree" for a new chat; `nil` until the core suggested.
    @State private var worktree: Bool?
    /// The text's own height, and the one the user dragged the editor to.
    @State private var textHeight: CGFloat = 0
    @State private var manualHeight: CGFloat?
    /// The composer without its editor.
    @State private var chromeHeight: CGFloat = 0
    /// Raised to put the caret in the message field.
    @State private var focusRequest = 0
    /// Where a dictation last took the message field's place.
    @State private var dictatedIn: DraftPlace?
    /// The edit of a queued message. Here, because the queue strip goes
    /// away with the last queued message.
    @State private var queueEdit = QueueEdit()

    /// The open chat's own; a send or file on its way keeps the one it
    /// started from.
    private var draft: Draft { session.draft }

    /// The mode the user chose for the new chat.
    private var draftMode: ModeChoice? { draft.mode(on: runOn, onPi: newChoice.agent == .pi) }

    private var openSummary: ChatSummary? {
        guard let chat = session.openChat else { return nil }
        return session.summary(of: chat.id, on: chat.place)
    }

    private var newChatProject: String? {
        switch session.selection {
        case .newChat(let project): project
        case .newSubchat: session.newSubchatParent?.chat.projectId
        default: nil
        }
    }

    /// The chat a new subchat is written for.
    private var parent: ChatSummary? { session.newSubchatParent?.chat }

    /// Where a new chat can run (this Mac first); a choice only when the
    /// project has a folder on more than one device.
    private var places: [Place] { parent == nil ? session.places(for: newChatProject) : [runOn] }

    /// The chosen place, else the project's default.
    private var runOn: Place {
        session.newSubchatParent?.place ?? session.newChatPlace(draft.pick, in: newChatProject)
    }

    /// Why the new chat can't start where the user wants it.
    private var placeProblem: String? {
        if parent != nil { return subchatProblem }
        guard let chat = session.openChat else { return session.newChatNotice(draft.pick, in: newChatProject) }
        // Before its first rows, the pane says it.
        guard chat.transcript.state.hasLoaded else { return nil }
        return chat.place.deviceId.flatMap(session.device)?.row.unreadNote(chat.id)
    }

    /// A subchat runs where its parent does, so it waits for that device.
    private var subchatProblem: String? {
        guard session.isAway(runOn) else { return nil }
        let blocked = runOn.deviceId.flatMap(session.device)?.isBlocked == true && runOn.deviceId.flatMap(session.device)?.isOnline == true
        return "\(session.name(of: runOn)) \(blocked ? "doesn't let this Mac run chats yet" : "can't be reached now"). The message waits."
    }

    /// A turn is in progress: Stop is offered, and what is sent waits for its
    /// end (`composer.md`, "Sending during a turn").
    private var isWorking: Bool { openSummary?.state == .running || openSummary?.state == .needsYou }

    /// The chat is on its way to another device: it takes no messages.
    private var isMoving: Bool { openSummary?.state == .moving }

    private var selectedMode: ChatMode? {
        if session.openChat != nil { return openSummary?.mode }
        if let parent { return AppSession.subchatMode(of: parent, agent: newChoice.agent, picked: draftMode?.mode) }
        return draftMode?.mode ?? session.projectMode(in: newChatProject, on: runOn, agent: newChoice.agent)
    }

    private var canChooseMode: Bool {
        if let chat = session.openChat, let summary = openSummary {
            return session.projectMode(in: summary.projectId, on: chat.place) != nil
        }
        return selectedMode != nil
    }

    /// What the Mode chip shows.
    private var modeState: ModeState {
        let project = openSummary?.projectId ?? newChatProject
        let minutes = session.fullAccessMinutes(in: project, on: session.openChat?.place ?? runOn)
        if session.openChat != nil, let openSummary { return ModeState(chat: openSummary, minutes: minutes) }
        var state = ModeState(
            mode: selectedMode ?? .auto, open: draftMode?.isOpen == true, minutes: minutes,
            local: newChoice.agent == .pi)
        if let parent {
            // It starts in Ask or Auto (chat.md, "Subchats").
            let full = parent.mode == .fullAccess
            state.limit = full ? .auto : parent.mode
            state.limitReason = full ? "Once the subchat runs" : ModeState.aboveParent(parent.mode)
        }
        return state
    }

    private var modePicker: some View {
        let chat = session.openChat
        return ModeChip(
            state: modeState, pick: changeMode,
            addHour: chat.map { chat in { Task { await session.addFullAccessHour(for: chat) } } },
            end: endFullAccess,
            leaveSandbox: { leaves in
                guard let chat else { return }
                changing { await session.setLeavesSandbox(leaves, for: chat) }
            },
            device: session.nameInSentence(of: chat?.place ?? runOn)
        )
        // A question asked in one chat never changes another.
        .id(chat?.id)
        .disabled(selectedMode == nil || draft.sending || settingMode)
    }

    private func chooseMode(_ choice: ModeChoice) {
        draft.choose(choice, on: runOn, onPi: newChoice.agent == .pi)
    }

    private func settleMode() {
        draft.settleMode(on: runOn, onPi: newChoice.agent == .pi)
    }

    private func changeMode(_ choice: ModeChoice) {
        guard let chat = session.openChat else {
            chooseMode(choice)
            return
        }
        changing { await session.setMode(choice, for: chat) }
    }

    private func endFullAccess() {
        guard let chat = session.openChat else {
            let agent = newChoice.agent
            let usual = session.projectMode(in: newChatProject, on: runOn, agent: agent)
            draft.endFullAccess(usually: usual, on: runOn, onPi: agent == .pi)
            return
        }
        changing { await session.endFullAccess(for: chat) }
    }

    /// A message sent meanwhile would still go in the mode before.
    private func changing(_ change: @escaping () async -> Void) {
        settingMode = true
        Task {
            await change()
            settingMode = false
        }
    }

    private var dictation: Dictation { session.dictation }

    private var canSend: Bool {
        switch dictation.field(in: draft.place) {
        case .recording: canSendMessage
        case .transcribing: false
        case .text: canSendMessage && (draft.hasText || draft.staged.contains { $0.core != nil })
        }
    }

    /// Everything but the message itself is there.
    private var canSendMessage: Bool {
        let staged = draft.staged
        let adding = staged.contains { $0.state == .staging }
        return !draft.sending && !settingMode && !isMoving && !adding && !modelRetired
            && (session.openChat != nil || canStart)
    }

    private var canStart: Bool {
        if case .newSubchat = session.selection { return parent != nil && subchatProblem == nil }
        return session.canStartNewChat(draft.pick, in: newChatProject)
    }

    /// The system's file picker; what's chosen is attached.
    private func pickFiles() {
        let draft = draft
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.prompt = "Attach"
        panel.begin { response in
            guard response == .OK else { return }
            session.attach(files: panel.urls, to: draft)
        }
    }

    /// The open chat's queue and stopped row.
    private var live: TranscriptLive? { session.openChat?.transcript.state.live }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if let chat = session.openChat, let live, !isMoving,
                let start = nextStart(live: live, subchats: session.openSubchats.map(\.row.chat))
            {
                TimelineView(.everyMinute) { time in
                    NextStartRow(
                        start: start, now: time.date, resume: { Task { await session.turn(.resume) } },
                        stop: { session.setStartsByItself(false, chat: chat.id, on: chat.place) })
                }
                .disabled(!isReachable(chat.place))
            }
            if let chat = session.openChat, let stop = live?.stop, !isWorking {
                StopRow(session: session, chat: chat, stop: stop) { moving = $0 }
            }
            if let reviews = live?.reviewing, !reviews.isEmpty {
                ReviewStrip(reviews: reviews)
            }
            if let servers = live?.servers, !servers.isEmpty {
                ServerStrip(servers: servers) { id in
                    Task { await session.turn(.stopServer(id: id)) }
                }
            }
            if let queue = live?.queue, !queue.isEmpty {
                QueueStrip(session: session, queue: queue, paused: live?.queuePaused ?? false,
                    card: live?.handover?.card, working: isWorking,
                    edit: queueEdit)
            }
            if let chat = session.openChat {
                let subchats = session.openSubchats
                if !subchats.isEmpty {
                    SubchatStrip(
                        subchats: subchats, folded: session.foldedStrips.contains(chat.id),
                        fold: { session.foldedStrips.toggle(chat.id) },
                        open: { session.select($0.placed.selection) }, dismiss: session.markSeen,
                        stopAll: { session.stopAll(chat.id, on: chat.place) })
                        .id(chat.id)
                }
            }
            if let chat = session.openChat, let servers = openSummary?.servers, !servers.isEmpty {
                ServerLines(servers: servers) { server in Task { await session.endServer(server, for: chat) } }
                    .disabled(!isReachable(chat.place))
            }
            if session.showsLocalModelWarning, (openSummary?.agent ?? newChoice.agent) == .pi {
                LocalModelNotice(read: session.readLocalModelWarning)
            }
            if let chat = session.openChat, let newer = openSummary?.newerModel, let open = openChoice(chat) {
                NewerModelNotice(
                    newer: newer.name,
                    current: open.choice.name(in: open.models),
                    switchTo: {
                        var choice = open.choice
                        choice.model = newer.id
                        setModel(choice, for: chat)
                    },
                    keep: { Task { await session.keepModel(for: chat) } })
                    .disabled(isMoving || !isReachable(chat.place))
            }
            if let handover = live?.handover {
                if let card = handover.card {
                    HandoverCard(handover: handover, card: card) { choice in
                        // Cancel gives the message back to the editor.
                        await session.answerHandover(choice)
                    }
                } else {
                    CatchUpLine(handover: handover)
                }
            }
            if let placeProblem {
                Text(verbatim: placeProblem)
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !draft.staged.isEmpty {
                AttachmentTiles(
                    tiles: draft.staged.map(AttachmentTileModel.init),
                    open: { tile in UUID(uuidString: tile.id).map(session.preview(staged:)) },
                    remove: { tile in UUID(uuidString: tile.id).map(session.removeStaged) })
                    .padding(.top, AitvarasTokens.Space.xs)
                    .padding(.trailing, AitvarasTokens.Space.sm)
            }
            DictationLines(dictation: dictation, place: draft.place)
            switch dictation.field(in: draft.place) {
            case .text: editor
            case .recording(let since):
                DictationStrip(
                    records: true, since: since, levels: dictation.levels, discard: { dictation.discard(in: draft.place) },
                    escape: { session.waiting.escape() }, send: { send() })
                    .frame(height: editorHeight)
                    .onAppear { dictatedIn = draft.place }
            case .transcribing:
                DictationStrip(records: false, discard: { dictation.discard(in: draft.place) })
                    .frame(height: editorHeight)
                    .onAppear { dictatedIn = draft.place }
            }
            HStack(spacing: AitvarasTokens.Space.s) {
                ComposerControls {
                    Button(action: pickFiles) {
                        Image(systemName: "paperclip").font(.system(size: AitvarasTokens.Text.body))
                    }
                    .buttonStyle(.aitvaras(.plain, shape: .icon))
                    .help("Attach files")
                    .accessibilityLabel("Attach files")
                    // The Model chip's lists, once per run (#282); here,
                    // because the chip itself is hidden until they arrive.
                    .task { await session.loadAgentModels() }
                } chips: {
                    if let chat = session.openChat {
                        deviceChip(chat)
                        openModelChip(chat)
                    } else {
                        newChatChips
                    }
                    if openSummary?.readsOnly == true {
                        Chip(text: "Read only", symbol: "eye")
                            .help("A review can read and run tests in the sandbox. It changes nothing.")
                    } else if canChooseMode {
                        modePicker
                    }
                } meters: { fold in
                    // A limit's reset may pass while the composer is open.
                    TimelineView(.everyMinute) { time in
                        meters(fold, now: time.date)
                    }
                }
                if isWorking, !canSend {
                    // Send's room until there is text, so typing takes none
                    // from the row.
                    Color.clear.frame(width: AitvarasTokens.Composer.sendSize).accessibilityHidden(true)
                }
                if dictation.isThere {
                    MicButton(recording: isRecording) { dictation.press(in: draft) }
                        .disabled(isMoving || draft.sending || isTranscribing)
                }
                if !isWorking || canSend {
                    Button {
                        send()
                    } label: {
                        Image(systemName: "arrow.up")
                            .font(.system(size: AitvarasTokens.Text.title2, weight: AitvarasTokens.FontWeight.semibold))
                    }
                    .buttonStyle(.aitvaras(.primary, shape: .send))
                    .disabled(!canSend)
                    .help(isWorking ? "Send: it goes out when this turn is done (Return)" : "Send (Return)")
                    .accessibilityLabel("Send")
                }
                if isWorking {
                    Button {
                        session.stopOpenChat()
                    } label: {
                        Image(systemName: "stop.fill").font(.system(size: AitvarasTokens.Text.body))
                    }
                    .buttonStyle(.aitvaras(.secondary, shape: .send))
                    .keyboardShortcut(".", modifiers: [.command])
                    .help("Stop. The chat doesn't start by itself then (⌘.)")
                    .accessibilityLabel("Stop")
                }
            }
            // Send comes and goes while a turn runs; the row stays as high.
            .frame(height: AitvarasTokens.Composer.sendSize)
        }
        .padding(.top, AitvarasTokens.Space.lg)
        .padding(.leading, AitvarasTokens.Space.md)
        .padding([.trailing, .bottom], AitvarasTokens.Space.sm)
        .overlay(alignment: .top) { ComposerGrip(height: editorHeight, manual: $manualHeight) }
        .glassPanel()
        .composerPlace()
        .onChange(of: barHeight, initial: true) { chromeHeight = max(0, barHeight - editorHeight) }
        .onAppear {
            draft.forgetUnusedMode()
            focusRequest += 1
        }
        .onChange(of: draft.focusAsked) { focusRequest += 1 }
        .task { await session.loadLocalModelWarning() }
        .onChange(of: draft.place, initial: true) { dictation.shows(draft.place) }
        .onDisappear { dictation.shows(nil) }
        .confirmationDialog(DictationWords.question, isPresented: Binding(
            get: { dictation.asksToDownload == draft.place }, set: { if !$0 { dictation.asksToDownload = nil } })
        ) {
            Button("Download", action: dictation.download)
        } message: {
            if let model = dictation.view?.model { Text(verbatim: DictationWords.explanation(model)) }
        }
        .onChange(of: contextSizeKey, initial: true) { noteContextSize() }
        .onChange(of: session.selection) {
            draft.forgetUnusedMode()
            clearAppliedModel()
            focusRequest += 1
        }
        // Another device has its own models.
        .onChange(of: runOn, initial: true) {
            session.settle(&draft.pick, on: runOn)
            settleMode()
        }
        // Full access on Pi keeps the sandbox, elsewhere it doesn't: nobody
        // leaves the sandbox by picking a model (local-models.md).
        .onChange(of: newChoice.agent == .pi, initial: true) {
            settleMode()
        }
        .onChange(of: isWorking) {
            clearAppliedModel()
        }
        .task(id: WorktreeKey(project: offersWorktree ? newChatProject ?? session.generalProjectId : nil, place: runOn)) {
            worktree = nil
            guard offersWorktree, let id = newChatProject ?? session.generalProjectId else { return }
            worktree = await session.suggestsWorktree(in: id, on: runOn)
        }
        .onChange(of: QueueEdit.Shown(chat: session.openChat?.id, queue: live?.queue.map(\.id) ?? [])) { _, shown in
            session.keepTyped(queueEdit.changed(chat: shown.chat, queue: shown.queue), in: queueEdit.chat)
        }
        .onDisappear { session.keepTyped(queueEdit.abandon(), in: queueEdit.chat) }
        .onChange(of: session.pendingMove, initial: true) {
            guard let destination = session.pendingMove, session.openChat != nil else { return }
            session.pendingMove = nil
            moving = destination
        }
        .sheet(item: Binding(get: { moving.map(MoveRequest.init) }, set: { moving = $0?.place })) { request in
            if let chat = session.openChat {
                MoveSheet(session: session, chat: chat, to: request.place) { moving = nil }
            }
        }
    }

    private var isRecording: Bool {
        if case .recording = dictation.field(in: draft.place) { true } else { false }
    }

    private var isTranscribing: Bool {
        if case .transcribing = dictation.field(in: draft.place) { true } else { false }
    }

    private var editor: some View {
        ComposerEditor(
            text: Bindable(draft).text, focusRequest: focusRequest,
            comesBack: dictatedIn == draft.place, submit: { send() },
            pasteFiles: { urls in
                session.attach(files: urls, to: draft)
                return true
            },
            pastePicture: { png in
                session.attach(picture: png, to: draft)
                return true
            },
            selected: { [draft] in draft.selected = $0 }, takeCaret: { [draft] in draft.takeCaret() },
            fontSize: Appearance.shared.chatSize)
            // A field per chat, so Undo never brings another chat's text.
            .id(draft.place)
            .frame(height: editorHeight)
            .background(alignment: .top) { textMeasure }
            .overlay(alignment: .topLeading) {
                if draft.text.isEmpty {
                    Text(isWorking ? "Message for after this turn" : "Message")
                        .font(.system(size: Appearance.shared.chatSize))
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                        .padding(.leading, 5)
                        .allowsHitTesting(false)
                }
            }
    }

    private var editorHeight: CGFloat {
        ComposerSize.editorHeight(
            content: textHeight, manual: manualHeight, transcript: max(0, paneHeight - chromeHeight))
    }

    /// The draft as the editor wraps it, to know how high it is.
    private var textMeasure: some View {
        Text(draft.text.isEmpty || draft.text.hasSuffix("\n") ? draft.text + " " : draft.text)
            .font(.system(size: Appearance.shared.chatSize))
            .padding(.horizontal, 5)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .hidden()
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { textHeight = $0 }
            .accessibilityHidden(true)
    }

    // MARK: Usage and context

    /// The agent whose limits count here, and where it runs.
    private var usageSource: (agent: ChatAgent, account: String?, place: Place)? {
        guard let chat = session.openChat else { return (newChoice.agent, newChoice.account, runOn) }
        return openSummary.flatMap { summary in summary.agent.map { ($0, summary.account, chat.place) } }
    }

    /// The chosen model's id and name, for its own limit.
    private var usageModel: [String] {
        guard let source = usageSource else { return [] }
        let model = session.openChat == nil ? newChoice.model : openSummary?.model ?? ""
        guard !model.isEmpty else { return [] }
        let known = session.models(of: source.agent, account: source.account, on: source.place).first { $0.id == model }
        return [model, known?.name].compactMap { $0 }
    }

    @ViewBuilder
    private func meters(_ fold: ComposerFold, now: Date) -> some View {
        let gauge = session.openChat?.transcript.state.live.context
        let usage = usageSource.flatMap { session.usage(of: $0.agent, account: $0.account, on: $0.place) }
        let readings = usage.map { UsageReading.capsule($0, model: usageModel, now: now) } ?? []
        // A local model has no limits; how fast it is stands in their place.
        let isLocal = session.openChat != nil && usageSource?.agent == .pi
        HStack(spacing: AitvarasTokens.Space.s) {
            if fold.hasWholeUsage {
                if let chat = session.openChat, let gauge { contextControls(gauge, for: chat) }
                if let usage, !readings.isEmpty {
                    usageButton(usage, readings, now: now) { UsageCapsule(readings: readings) }
                }
                if isLocal { SpeedPill(tokensPerSecond: gauge?.tokensPerSecond) }
            } else if gauge != nil || !readings.isEmpty {
                usageButton(usage, readings, now: now, context: gauge) {
                    MiniUsageCapsule(readings: readings, context: gauge.map { Self.share($0) ?? 0 })
                }
            }
        }
    }

    /// A capsule that opens the details above it.
    private func usageButton(
        _ usage: AgentUsage?, _ readings: [UsageReading], now: Date, context: ContextGauge? = nil,
        @ViewBuilder label: () -> some View
    ) -> some View {
        let limits = readings.map { "\($0.name): \($0.percent.map { "\($0)% used" } ?? "not known")" }
        let spoken = (limits + (context.map { [Self.summary($0), speed($0)].compactMap(\.self) } ?? [])).joined(separator: ", ")
        return Button { showingUsage.toggle() } label: { label() }
            .buttonStyle(.plain)
            .help(spoken)
            .accessibilityLabel("Usage. \(spoken)")
            .popover(isPresented: $showingUsage, arrowEdge: .top) {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) {
                    if let usage {
                        UsageDetails(
                            agent: usage.agent == .codex ? "Codex" : "Claude", readings: UsageReading.readings(usage.limits, now: now),
                            now: now)
                    }
                    if let context, let chat = session.openChat {
                        contextDetails(context, for: chat)
                    }
                }
                .figuresPanel()
            }
    }

    private static func share(_ gauge: ContextGauge) -> Double? {
        guard let used = gauge.usedTokens, let window = gauge.windowTokens, window > 0 else { return nil }
        return Double(used) / Double(window)
    }

    private static func percent(_ share: Double) -> String {
        share.formatted(.percent.precision(.fractionLength(0)))
    }

    private static func summary(_ gauge: ContextGauge) -> String {
        share(gauge).map { "Context: \(percent($0)) used" } ?? "Context: not reported"
    }

    /// "42 tokens per second", for a local model.
    private func speed(_ gauge: ContextGauge) -> String? {
        usageSource?.agent == .pi ? SpeedPill.spoken(gauge.tokensPerSecond) : nil
    }

    /// "50k of 200k tokens. Aitvaras added 12 KB since the last reset".
    static func contextNote(_ gauge: ContextGauge) -> String {
        let added = "Aitvaras added \(gauge.addedBytes.formatted(.byteCount(style: .file))) since the last reset"
        guard let used = gauge.usedTokens, let window = gauge.windowTokens else { return added }
        return "\(CatchUpLine.tokens(used)) of \(CatchUpLine.tokens(window)) tokens. \(added)"
    }

    private func compactButton(_ gauge: ContextGauge, for chat: OpenChat) -> some View {
        Button(gauge.compactQueued ? "Compact Queued" : "Compact Now") {
            requestingCompaction = true
            Task {
                defer { requestingCompaction = false }
                await session.compact(chat)
            }
        }
        .disabled(isMoving || gauge.compactQueued || requestingCompaction)
    }

    /// A new chat's device and agent.
    @ViewBuilder
    private var newChatChips: some View {
        // Always there, for this Mac too (DS26).
        ChipPicker(chip: deviceFace(runOn)
        ) { close in
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                PickerList(title: "Runs on", options: places.map { choice in
                    deviceOption(choice, selected: choice == runOn) {
                        choose(choice)
                        close()
                    }
                })
                if parent == nil { otherDevices(close) }
                if offersWorktree {
                    Toggle(isOn: Binding(get: { worktree == true }, set: { worktree = $0 })) {
                        HStack(spacing: AitvarasTokens.Space.s) {
                            PickerMark(symbol: "arrow.triangle.branch")
                            Text("Own worktree")
                            Spacer(minLength: 0)
                        }
                    }
                    .toggleStyle(.aitvaras)
                    .padding(.horizontal, AitvarasTokens.Space.s)
                }
            }
        }
        .help(parent == nil ? "Runs on \(session.name(of: runOn))" : "A subchat you start runs where its parent does")
        // The lists of the device that runs the chat; another device's
        // come from its last status report.
        ModelChip(
            choice: newChoice, models: session.agentModels(on: runOn), agents: session.agents(on: runOn),
            accounts: session.accounts(on: runOn) ?? [], usage: session.usageReadings(on: runOn),
            problems: session.agentProblems(on: runOn), notes: session.modelNotes(on: runOn),
            sizes: session.contextSizes(on: runOn), leavesToDevice: runOn != .mac,
            local: session.localModels(on: runOn),
            newChat: parent.flatMap { parent in
                parent.restricted ? { session.select(.newChat(project: parent.projectId)) } : nil
            },
            opened: { checkAgents(on: runOn) }
        ) { choice in
            draft.pick.pick(choice, on: runOn)
        }
        .task(id: runOn) { refreshModels(on: runOn) }
        // Its state on the chip.
        .task(id: LocalModelsKey(place: runOn, shown: showsLocalModels)) {
            if showsLocalModels { await session.watchModelServers(on: runOn) }
        }
        // The project's agent and model for new chats (settings, #232),
        // from this Mac's settings, unless the user picked. Another device
        // takes only the agent from it.
        // Again when a model list arrives: an alias is looked up in it, and a
        // server that answers now may have the model to start on.
        .task(id: AgentDefaultKey(
            project: newChatProject ?? session.generalProjectId, models: session.agentModels, servers: session.macModelServers,
            accounts: session.accounts(on: .mac)?.map(\.id))
        ) {
            await session.loadNewChatDefault(for: newChatProject)
        }
        if offersWorktree {
            WorktreeChip(on: worktree == true) { worktree = !(worktree ?? false) }
        }
    }

    /// The new chat may start on a local model.
    private var showsLocalModels: Bool {
        newChoice.agent == .pi
    }

    /// The new chat's agent, model and effort: the user's pick, else this
    /// Mac's project default for a chat here.
    private var newChoice: ModelChoice {
        if let parent { return draft.pick.choice ?? AppSession.subchatChoice(of: parent) }
        return session.newChoice(draft.pick, in: newChatProject, on: runOn)
    }

    /// The user wants the new chat on `place`.
    private func choose(_ place: Place) {
        draft.pick.choose(place)
        session.settle(&draft.pick, on: runOn)
    }

    /// The open chat's model, where its CLI's list on the device that runs
    /// it offers a choice, the model is gone from it, or another agent
    /// runs there (#282).
    private func openChoice(_ chat: OpenChat) -> (choice: ModelChoice, models: [ChatModel])? {
        guard let summary = openSummary, let agent = summary.agent else { return nil }
        let models = session.models(of: agent, account: summary.account, on: chat.place)
        let choice = ModelChoice(
            agent: agent, model: summary.model, effort: summary.effort, account: summary.account)
        if accountGone(chat) || agent == .pi || session.runsLocalModels(on: chat.place) { return (choice, models) }
        let offersChoice = models.count > 1 || models.contains { $0.efforts.count > 1 }
            || openAgents(chat).count > 1 || (session.accounts(on: chat.place)?.count ?? 0) > 1
        return offersChoice || choice.isRetired(in: models) ? (choice, models) : nil
    }

    /// The agents the open chat can run on: those whose CLI answered on
    /// its device, and the one it has.
    private func openAgents(_ chat: OpenChat) -> [ChatAgent] {
        if session.accounts(on: chat.place)?.isEmpty == false { return session.agents(on: chat.place) }
        let lists = session.agentModels(on: chat.place)
        return ChatAgent.all.filter { lists[$0] != nil || $0 == openSummary?.agent }
    }

    /// The chat's account was removed on its device: another has to be
    /// picked before it goes on (#344).
    private func accountGone(_ chat: OpenChat) -> Bool {
        guard isReachable(chat.place), let summary = openSummary, let agent = summary.agent, agent != .pi,
              let accounts = session.accounts(on: chat.place), !accounts.isEmpty
        else { return false }
        return !accounts.contains { $0.id == summary.account ?? agent.backend }
    }

    /// The open chat's model is gone from its CLI's list and another can be
    /// picked: Send waits.
    private var modelRetired: Bool {
        guard let chat = session.openChat, let open = openChoice(chat) else { return false }
        if open.choice.agent == .pi {
            // Not while its server is only away: the message says so then.
            return isReachable(chat.place) && !open.choice.model.isEmpty
                && localModel(choice: open.choice.model, servers: session.modelServers(on: chat.place)).state == .gone
        }
        return accountGone(chat) || open.choice.holdsSend(in: open.models, reachable: isReachable(chat.place))
    }

    /// This Mac may use it now: it is online and lets this Mac run chats.
    private func isReachable(_ place: Place) -> Bool {
        place.deviceId.map { session.device($0)?.takesChats == true } ?? true
    }

    /// Says "applies next" only once the chat has the new model: one its
    /// device refused changes nothing.
    private func setModel(_ choice: ModelChoice, for chat: OpenChat) {
        Task {
            if await session.setModel(choice, for: chat), session.openChat?.id == chat.id, isWorking {
                pendingModel = chat.id
            }
        }
    }

    /// The turn the change waited for is over: the next one has the model.
    private func clearAppliedModel() {
        if !isWorking, pendingModel == session.openChat?.id { pendingModel = nil }
    }

    /// The open chat's turn said how large its model's context is.
    private func noteContextSize() {
        guard let key = contextSizeKey, let summary = openSummary else { return session.contextSizes.shows(nil) }
        session.contextSizes.shows((key.chat, key.working, key.window, summary.agent, summary.model))
    }

    private struct ContextSizeKey: Equatable {
        let chat: String, working: Bool, window: UInt64?
    }

    private var contextSizeKey: ContextSizeKey? {
        session.openChat.flatMap { chat in
            openSummary == nil ? nil : ContextSizeKey(
                chat: chat.id, working: isWorking, window: chat.transcript.state.live.context?.windowTokens)
        }
    }

    private func openModelChip(_ chat: OpenChat) -> some View {
        Group {
            if let open = openChoice(chat) {
                let agents = openAgents(chat)
                let local = session.localModels(on: chat.place)
                ModelChip(
                    choice: open.choice, models: session.agentModels(on: chat.place), agents: agents,
                    accounts: session.accounts(on: chat.place) ?? [], switching: AgentSwitch.notes(
                        AgentOption.all(agents, accounts: session.accounts(on: chat.place) ?? [], models: [:])
                            + (local == nil ? [] : [.local]),
                        current: open.choice.backend, sessions: live?.sessions ?? [], handover: live?.handover),
                    usage: session.usageReadings(on: chat.place), problems: session.agentProblems(on: chat.place),
                    notes: session.modelNotes(on: chat.place), sizes: session.contextSizes(on: chat.place),
                    pending: pendingModel == chat.id && isWorking, reachable: isReachable(chat.place),
                    gone: accountGone(chat), local: local,
                    newChat: openSummary.flatMap { chat in
                        chat.restricted ? { session.select(.newChat(project: chat.projectId)) } : nil
                    },
                    opened: { checkAgents(on: chat.place) }
                ) { choice in
                    setModel(choice, for: chat)
                }
                .disabled(isMoving || draft.sending || !isReachable(chat.place))
            }
        }
        .task(id: chat.place) { refreshModels(on: chat.place) }
        .task(id: LocalModelsKey(place: chat.place, shown: openSummary?.agent == .pi)) {
            if openSummary?.agent == .pi { await session.watchModelServers(on: chat.place) }
        }
    }

    /// The model picker opened. Only then, not when the composer appears:
    /// the sign-in check runs the CLIs.
    private func checkAgents(on place: Place) {
        refreshModels(on: place)
        if place == .mac { Task { await session.loadModelNotes() } }
        if place == .mac { Task { await session.refreshSignIn() } }
    }

    /// Another device's lists as its last status report has them.
    private func refreshModels(on place: Place) {
        if let id = place.deviceId { session.device(id)?.refreshModels() }
    }

    private struct WorktreeKey: Equatable {
        let project: String?, place: Place
    }

    /// Git projects' new chats may work in their own worktree, on any device.
    private var offersWorktree: Bool {
        guard session.openChat == nil, let id = newChatProject ?? session.generalProjectId else { return false }
        return session.projects.rows.first { $0.id == id }?.storage == .git
    }

    /// Devices that can't take the new chat yet, and what's missing: the
    /// user's yes there (D35), or a folder for the project.
    @ViewBuilder private func otherDevices(_ close: @escaping () -> Void) -> some View {
        ForEach(session.blockedDevices, content: blockedDevice(close))
        ForEach(session.placesWithoutFolder(for: newChatProject), id: \.self) { choice in
            PickerRow(title: session.name(of: choice), detail: "Choose the project's folder there") {
                close()
                choose(choice)
                if let project = newChatProject { session.chooseFolder(for: project, on: choice) }
            } icon: {
                PickerMark(symbol: deviceSymbol(choice))
            } extra: {
                Text("Choose a folder…")
                    .font(.aitvaras(.caption))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
    }

    /// A device that doesn't let this Mac use it: greyed out, and Allow…
    /// opens the switch on its page.
    private func blockedDevice(_ close: @escaping () -> Void) -> (PairedDevice) -> AnyView {
        { device in
            AnyView(HStack(spacing: AitvarasTokens.Space.xs) {
                PickerRow(title: device.name) {} icon: {
                    PickerMark(symbol: device.symbol)
                } extra: {
                    Text("Not allowed")
                        .font(.aitvaras(.caption))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                .disabled(true)
                Button("Allow…") {
                    close()
                    session.showDevice(.device(device.id))
                }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
            })
        }
    }

    /// This Mac is its icon alone; another device has its name.
    private func deviceFace(_ place: Place) -> Chip {
        Chip(
            text: session.name(of: place), symbol: deviceSymbol(place), opensMenu: true, shortens: true,
            iconOnly: place == .mac)
    }

    private func deviceSymbol(_ place: Place) -> String {
        place.deviceId.map { session.device($0)?.symbol ?? "server.rack" } ?? "laptopcomputer"
    }

    /// A device in the picker, with the agents that answered on it.
    private func deviceOption(_ place: Place, selected: Bool, action: @escaping () -> Void) -> PickerOption {
        let lists = session.agentModels(on: place)
        let agents = (session.accounts(on: place).map { $0.map(\.title) }
            ?? ChatAgent.all.filter { lists[$0]?.isEmpty == false }.map(\.title))
            + (LocalModels.any(in: session.modelServers(on: place)) ? [AgentOption.local.title] : [])
        let listed = agents.joined(separator: ", ")
        let reachable = isReachable(place)
        let status = place.deviceId.flatMap { session.device($0) }
            .map { $0.isOnline && $0.isBlocked ? "Not allowed" : $0.row.status } ?? ""
        return PickerOption(
            id: place.deviceId ?? "mac", symbol: deviceSymbol(place), title: session.name(of: place),
            detail: reachable && !listed.isEmpty ? listed : status, selected: selected, enabled: selected || reachable,
            action: action)
    }

    /// The context pill; it opens how much is used and Compact Now.
    private func contextControls(_ gauge: ContextGauge, for chat: OpenChat) -> some View {
        let summary = Self.summary(gauge) + (speed(gauge).map { ", \($0)" } ?? "")
        return Button { showingContext.toggle() } label: { ContextPill(used: Self.share(gauge) ?? 0) }
            .buttonStyle(.plain)
            .help(summary)
            .accessibilityLabel(summary)
            .popover(isPresented: $showingContext, arrowEdge: .top) {
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.lg) { contextDetails(gauge, for: chat) }
                    .figuresPanel()
            }
    }

    @ViewBuilder
    private func contextDetails(_ gauge: ContextGauge, for chat: OpenChat) -> some View {
        MeterRow(
            name: "Context", value: Self.share(gauge).map(Self.percent) ?? "–",
            fraction: Self.share(gauge) ?? 0, gradient: AitvarasTokens.Gradient.dusk,
            note: Self.contextNote(gauge))
        if let speed = speed(gauge) {
            Text(gauge.tokensPerSecond == nil ? speed : "Last answer: \(speed)")
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        if gauge.canCompact || gauge.compactQueued {
            compactButton(gauge, for: chat).buttonStyle(.aitvaras(.secondary))
        }
    }

    /// Where the open chat runs; choosing another device moves it there.
    private func deviceChip(_ chat: OpenChat) -> some View {
        let targets = session.moveTargets(from: chat.place)
        let offline = session.devices.filter { !$0.isOnline }.map { Place.device($0.id) }.filter { $0 != chat.place }
        return ChipPicker(chip: deviceFace(chat.place)
        ) { close in
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                PickerList(title: "Runs on", options: [chat.place].map { deviceOption($0, selected: true, action: close) }
                + (targets + offline).map { target in
                    deviceOption(target, selected: false) {
                        close()
                        moving = target
                    }
                })
                ForEach(session.blockedDevices.filter { .device($0.id) != chat.place }, content: blockedDevice(close))
            }
        }
        .disabled((targets.isEmpty && session.blockedDevices.isEmpty) || isMoving || draft.sending)
        .help("Runs on \(session.name(of: chat.place))" + (targets.isEmpty ? "" : ". Move to another device"))
    }

    private func send() {
        guard canSend else { return }
        // Everything the send needs is read now: another chat may be open
        // by the time it is through.
        let draft = draft
        let chat = session.openChat
        let (mode, choice, project, place) = (selectedMode, newChoice, newChatProject, runOn)
        let openFullAccess = draftMode?.isOpen == true
        let inWorktree = offersWorktree && worktree == true
        let session = session
        let parent = parent?.id
        let shown = session.selection
        let work: Dictation.Send = { message, attachments in
            if let chat { return await session.send(message, attachments: attachments, to: chat) }
            // With no model named, another device applies its own
            // project default, which an older one also understands.
            let started = await session.startChat(
                from: draft, in: project, on: place, agent: choice.agent, text: message, mode: mode,
                openFullAccess: openFullAccess, worktree: inWorktree, attachments: attachments,
                model: choice.sentModel, effort: choice.sentEffort, account: choice.account, parent: parent, shown: shown)
            // The project remembers the choice now.
            if started {
                draft.pick = NewChatPick()
                draft.choose(nil, on: place, onPi: false)
            }
            return started
        }
        // The message is complete once what was said is text.
        if isRecording { dictation.stop(send: work) } else { draft.send(work) }
    }
}

/// When to ask the model servers again.
private struct LocalModelsKey: Equatable {
    let place: Place
    let shown: Bool
}

/// "Own worktree" for a new chat in a git project; in the compact pill it
/// is a switch in the Device menu instead (L4).
private struct WorktreeChip: View {
    let on: Bool
    let toggle: () -> Void
    @Environment(\.chipInPill) private var inPill

    var body: some View {
        if !inPill {
            Button(action: toggle) {
                Chip(text: "Own worktree", symbol: "arrow.triangle.branch", tone: on ? .on : .neutral)
            }
            .buttonStyle(.plain)
            .help(on ? "Own worktree and branch" : "Works in the checkout")
            .accessibilityAddTraits(on ? .isSelected : [])
        }
    }
}

/// Minutes left of Full access.
struct FullAccessClock: Equatable {
    let endsMs: UInt64

    /// Whole minutes left, rounded up, never below 0.
    func minutes(at date: Date) -> Int {
        let left = Double(endsMs) / 1000 - date.timeIntervalSince1970
        return max(0, Int((left / 60).rounded(.up)))
    }
}

/// Full access in a chat the user started runs without Aitvaras's sandbox;
/// the header always says so (D31).
struct UnsandboxedBadge: View {
    /// Full access is off, but the running turn began in it.
    var endsWithTurn = false

    var body: some View {
        Chip(text: "Outside the sandbox", symbol: "exclamationmark.shield", tone: .risk, small: true)
            .help(endsWithTurn
                ? "This turn still runs without the sandbox, so it asks about everything"
                : "Runs without the sandbox, with your access to files and network")
            .accessibilityLabel(endsWithTurn ? "Outside the sandbox until this turn ends" : "Full access, outside the sandbox")
    }
}

extension ChatMode {
    /// Ask allows least.
    var rank: Int {
        switch self {
        case .ask: 0
        case .auto: 1
        case .fullAccess: 2
        }
    }

    var title: String {
        switch self {
        case .ask: "Ask"
        case .auto: "Auto"
        case .fullAccess: "Full access"
        }
    }

    var symbol: String {
        switch self {
        case .ask: "shield"
        case .auto: "sparkle"
        case .fullAccess: "exclamationmark.shield"
        }
    }

    var explanation: String {
        switch self {
        case .ask: "Asks before edits and commands"
        case .auto: "Edits on its own, asks when it's risky"
        case .fullAccess: "Skips routine approvals"
        }
    }
}

/// What the new chat's default agent depends on.
private struct AgentDefaultKey: Equatable {
    let project: String?
    let models: [ChatAgent: [ChatModel]]
    let servers: [ModelServerRow]?
    let accounts: [String]?
}
