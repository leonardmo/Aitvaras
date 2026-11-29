import SwiftUI
import AppKit
import UniformTypeIdentifiers
import AitvarasAgents
import AitvarasAgent
import AitvarasStore
import AitvarasCore

/// One transcript and composer, observing the application-owned chat manager.
struct AgentChatView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var chat: ChatModel
    let chatID: UUID
    var canSend = true
    var workspaceError: String? = nil
    var compact = false

    @State private var showingChanges = false
    @State private var displayedWorktree: AgentWorktree?
    @State private var visibilityID = UUID()
    @State private var gitProject = false
    @State private var composerFocusRequest: UUID?
    @State private var transcriptHeight: CGFloat = 0
    @State private var sendScrollRequest: UUID?
    @State private var composerHeight: CGFloat = 0
    @State private var turnTimes: [UUID: AgentTurnTime] = [:]
    @State private var findVisible = false
    @State private var findQuery = ""
    @State private var findIndex = 0
    @State private var findOptions = ChatFind.Options()
    @State private var findTarget: ChatScrollTarget?
    @FocusState private var findFocused: Bool

    private var gatewayApprovals: [GatewayApprovalRequest] {
        model.gatewayInlineApprovals.filter { $0.invocation.presentation == .inline(chatID: chatID) }
    }

    var body: some View {
        // The header stacks above the split view. As a safe-area inset it was
        // drawn over the transcript: NSSplitView doesn't pass the inset on, so
        // the first rows hid under the header and others peeked out below it.
        VStack(spacing: 0) {
            if !compact {
                if let project = currentProject, model.selectedWorkspaceChatID == chatID {
                    projectHeader(project)
                }
                if findVisible { findBar(matches: currentFindMatches()) }
                versionSwitcher
                GatewaySuggestionBar()
            }
            HSplitView {
                transcript.frame(minWidth: 300)
                if !compact, showingChanges, let changes = chat.changes {
                    AgentChangesView(chat: chat, owner: chatID, changes: changes).id(chatID)
                }
            }
        }
        .environment(\.chatResourceScope, chat.resourceScope)
        .toolbar {
            AgentWakeBadge(manager: model.agentSessionManager, chatID: chatID)
            if !compact, chat.pullRequest != nil || chat.pullRequestBinding != nil {
                AgentPullRequestBar(chat: chat)
            }
            if !compact {
                Button { showingChanges.toggle() } label: {
                    Label("\(chat.changes?.files.count ?? 0)", systemImage: "doc.text")
                        .labelStyle(.titleAndIcon).monospacedDigit()
                }
                .help(showingChanges ? "Hide changes" : "Show changes").accessibilityLabel("Changes")
                .accessibilityValue("\(chat.changes?.files.count ?? 0) changed files")
                .accessibilityIdentifier("chat.changes")
            }
            Button { chat.prepareSideQuestion(); composerFocusRequest = UUID() } label: {
                Label("Side question", systemImage: "questionmark.bubble").labelStyle(.iconOnly)
            }
            .disabled(!chat.canAskSideQuestion)
            .help(chat.canAskSideQuestion ? "Ask about this chat without adding a message" : AgentConversationText.sideQuestionUnavailable)
            .accessibilityIdentifier("chat.sideQuestion.action")
        }
        .task(id: chatID) {
            showingChanges = false
            guard model.selectedWorkspaceChatID == chatID else { return }
            chat.select(chatID)
            await chat.refreshNativePreview()
            await chat.refreshChanges()
            await chat.refreshPullRequest()
            while !compact, !Task.isCancelled {
                await chat.refreshChanges()
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
            }
        }
        .task(id: model.selectedWorkspaceChatID) {
            displayedWorktree = model.selectedWorkspaceChatID == chatID
                ? (try? model.stores?.agentWorktree(chatID: chatID)) : nil
        }
        .onAppear { chat.showChat(chat.chatID, surface: visibilityID); if compact { composerFocusRequest = UUID() } }
        .onDisappear { chat.showChat(nil, surface: visibilityID) }
        .onChange(of: chatID) { chat.showChat(chat.chatID, surface: visibilityID) }
        .task(id: chat.newProjectID) {
            gitProject = false
            guard chat.chatID == nil, let projectID = chat.newProjectID,
                  let folder = try? model.stores?.workspaceFolders(projectID: projectID).first else { return }
            gitProject = (try? await GitWorkspace().repository(at: URL(fileURLWithPath: folder.path))) != nil
        }
        .onChange(of: model.companionFocusRequest) {
            if compact { composerFocusRequest = UUID() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                chat.markChatOpened(chatID, clearingManualUnread: false)
                Task { await chat.refreshNativePreview() }
            }
        }
    }

    private var currentProject: WorkspaceProject? {
        guard let projectID = model.selectedWorkspaceChat?.projectID else { return nil }
        return model.workspaceProjects.first { $0.id == projectID }
    }

    private func projectHeader(_ project: WorkspaceProject) -> some View {
        HStack(spacing: 12) {
            Button {
                SettingsNavigation.open(.project(project.id, section: .general))
            } label: {
                Label(project.title, systemImage: "folder")
                    .lineLimit(1).truncationMode(.middle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Project settings")
            .accessibilityValue(project.title)
            .accessibilityIdentifier("chat.header.project")
            .help("Open Project Settings for \(project.title)")

            if let worktree = displayedWorktree, worktree.chatID == chatID {
                Label(worktree.branch, systemImage: "arrow.triangle.branch")
                    .lineLimit(1).truncationMode(.middle)
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Worktree")
                    .accessibilityValue(worktree.branch)
                    .accessibilityIdentifier("chat.header.worktree")
                    .help(worktree.worktreePath)
            }
            Spacer(minLength: 0)
        }
        .font(.caption)
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .frame(maxWidth: 760)
        .frame(maxWidth: .infinity)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
    }

    /// The last row of each turn, mapped to the turn's root input ID.
    static func turnEnds(_ rows: [AgentTranscriptRow], roots: Set<UUID>) -> [AgentTranscriptRow.ID: UUID] {
        var ends: [AgentTranscriptRow.ID: UUID] = [:]
        var root: UUID?, last: AgentTranscriptRow.ID?
        for row in rows {
            if case .entry(let entry) = row, roots.contains(entry.id) {
                if let root, let last { ends[last] = root }
                root = entry.id
            }
            last = row.id
        }
        if let root, let last { ends[last] = root }
        return ends
    }

    /// Earlier versions left by editing a sent message (#76), read-only.
    @ViewBuilder private var versionSwitcher: some View {
        let versions = (try? model.stores?.chatVersions(of: chatID)) ?? [chatID]
        if versions.count > 1, let index = versions.firstIndex(of: chatID) {
            HStack(spacing: 6) {
                Spacer(minLength: 0)
                if index < versions.count - 1 {
                    Text("Earlier version · read-only").font(.caption).foregroundStyle(.secondary)
                }
                Button("Previous version", systemImage: "chevron.left") { model.openWorkspaceChat(versions[index - 1]) }
                    .disabled(index == 0)
                Text("\(index + 1) / \(versions.count)").font(.caption).monospacedDigit()
                    .accessibilityIdentifier("chat.version.position")
                Button("Next version", systemImage: "chevron.right") { model.openWorkspaceChat(versions[index + 1]) }
                    .disabled(index == versions.count - 1)
            }
            .labelStyle(.iconOnly).buttonStyle(.borderless).controlSize(.small)
            .padding(.horizontal, 12).padding(.vertical, 4)
            .help("This chat was edited. Earlier versions stay readable.")
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.versions")
        }
    }

    /// ⌘F / ⌘G / ⇧⌘G in the companion panel; the main window uses Edit > Find in Chat.
    private func findShortcuts(matches: [ChatFind.Match]) -> some View {
        Group {
            Button("Find in chat") { findVisible = true; findFocused = true }
                .keyboardShortcut("f", modifiers: .command)
            Button("Find next") { stepFind(1, matches) }.keyboardShortcut("g", modifiers: .command)
            Button("Find previous") { stepFind(-1, matches) }.keyboardShortcut("g", modifiers: [.command, .shift])
        }
        .opacity(0).frame(width: 0, height: 0).accessibilityHidden(true)
    }

    private func currentFindMatches() -> [ChatFind.Match] {
        ChatFind.matches(in: AgentTranscriptRow.rows(chat.displayEntries.filter { !planCardShows($0) },
            activeInputID: chat.state?.isRunning == true ? chat.state?.inputID : nil), query: findQuery, options: findOptions)
    }

    private func stepFind(_ step: Int, _ matches: [ChatFind.Match]) {
        guard !matches.isEmpty else { return }
        findIndex = ((min(findIndex, matches.count - 1) + step) % matches.count + matches.count) % matches.count
        jumpToMatch(matches[findIndex])
    }

    private func jumpToMatch(_ match: ChatFind.Match) {
        switch match.rowID {
        case .entry(let id): findTarget = .init(destination: .entry(id))
        case .activity: findTarget = .init(destination: .row(match.rowID))
        }
    }

    private func findBar(matches: [ChatFind.Match]) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            TextField("Find in chat", text: $findQuery)
                .textFieldStyle(.plain)
                .focused($findFocused)
                .onSubmit { stepFind(NSEvent.modifierFlags.contains(.shift) ? -1 : 1, matches) }
                .onChange(of: findQuery) {
                    findIndex = 0
                    let fresh = ChatFind.matches(in: AgentTranscriptRow.rows(chat.displayEntries.filter { !planCardShows($0) },
                        activeInputID: chat.state?.isRunning == true ? chat.state?.inputID : nil), query: findQuery, options: findOptions)
                    if let first = fresh.first { jumpToMatch(first) }
                }
                .onExitCommand { closeFind() }
                .accessibilityIdentifier("chat.find.field")
            Text(findQuery.isEmpty ? "" : matches.isEmpty ? "No results" : "\(min(findIndex, matches.count - 1) + 1) of \(matches.count)")
                .font(.caption).monospacedDigit().foregroundStyle(.secondary)
                .accessibilityIdentifier("chat.find.count")
            Menu {
                Toggle("Include tool calls and output", isOn: $findOptions.includeTools)
                Toggle("Match case", isOn: $findOptions.matchCase)
            } label: { Image(systemName: "line.3.horizontal.decrease.circle") }
                .menuStyle(.borderlessButton).fixedSize().help("Find options")
            ControlGroup {
                Button("Previous", systemImage: "chevron.up") { stepFind(-1, matches) }
                Button("Next", systemImage: "chevron.down") { stepFind(1, matches) }
            }
            .labelStyle(.iconOnly).fixedSize().disabled(matches.isEmpty)
            Button("Done") { closeFind() }.controlSize(.small)
                .accessibilityIdentifier("chat.find.done")
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityIdentifier("chat.find")
    }

    private func closeFind() {
        findVisible = false; findQuery = ""; findTarget = nil; findIndex = 0
    }

    private var transcript: some View {
        let entries = chat.displayEntries
        let isRunning = chat.state?.isRunning == true
        let rows = AgentTranscriptRow.rows(entries.filter { !planCardShows($0) },
                                          activeInputID: isRunning ? chat.state?.inputID : nil)
        let latestActivityID = rows.last { row in
            if case .activity = row { return true }
            return false
        }?.id
        let pendingItemIDs = Set((chat.state?.pendingCards ?? []).compactMap(\.scope.itemID))
        let matches = findVisible ? ChatFind.matches(in: rows, query: findQuery, options: findOptions) : []
        let current = matches.isEmpty ? nil : matches[min(findIndex, matches.count - 1)]
        return ChatTranscriptScroll(sendRequest: sendScrollRequest, overlayBottom: composerHeight, scrollTarget: findTarget) {
            let turnEnds = Self.turnEnds(rows, roots: Set(turnTimes.keys))
            let showsWorkingLabel: Bool = {
                guard isRunning, case .entry(let last)? = rows.last else { return false }
                return ["user", "wakeup", "continued", "automaticContinuation"].contains(last.kind)
                    && (chat.state?.pendingCards ?? []).isEmpty && gatewayApprovals.isEmpty
            }()
            LazyVStack(alignment: .leading, spacing: 18) {
                ForEach(rows) { row in
                    VStack(alignment: .leading, spacing: 6) {
                    Group {
                    switch row {
                    case .entry(let entry):
                        transcriptRow(entry, streaming: chat.state?.isStreaming(entryID: entry.id) == true).id(entry.id)
                    case .activity(_, let entries, let isLive):
                        AgentActivityPanel(entries: entries, isLive: isLive, isLatest: row.id == latestActivityID) { entry, featured in
                            transcriptRow(entry, streaming: chat.state?.isStreaming(entryID: entry.id) == true,
                                          commandFeatured: featured,
                                          commandAwaitingApproval: isLive && entry.toolItemID.map(pendingItemIDs.contains) == true)
                        }
                    }
                    }
                    .environment(\.chatFindHighlight, matches.isEmpty ? nil
                        : ChatFindHighlight(query: findQuery.trimmingCharacters(in: .whitespacesAndNewlines),
                                            current: current?.rowID == row.id, matchCase: findOptions.matchCase))
                    // While only "Working…" shows, it carries the timer itself.
                    if let root = turnEnds[row.id], let time = turnTimes[root],
                       !(showsWorkingLabel && chat.state?.inputID == root) {
                        TurnDurationLabel(time: time, running: isRunning && chat.state?.inputID == root)
                    }
                    }
                }
                if showsWorkingLabel {
                    AgentWorkingLabel(startedAt: chat.state?.inputID.flatMap { turnTimes[$0]?.startedAt })
                }
                ForEach(Array((chat.state?.pendingCards ?? []).enumerated()), id: \.element.identity) { index, request in
                    requestCard(request, index: index)
                }
                ForEach(gatewayApprovals) { request in
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Allow \(request.toolName)?").font(.headline)
                        if let reason = request.reason {
                            Text(reason).font(.caption).foregroundStyle(.secondary)
                        }
                        DisclosureGroup("Arguments") {
                            Text(verbatim: request.arguments.jsonString)
                                .font(.caption.monospaced()).textSelection(.enabled)
                        }
                        HStack {
                            Button("Deny") { Task { await model.decideGatewayApproval(request, allow: false) } }
                            Button("Allow once") { Task { await model.decideGatewayApproval(request, allow: true) } }
                        }
                        if request.canAlwaysAllow {
                            Button("Always allow in this project") {
                                Task { await model.decideGatewayApproval(request, allow: true, forProject: true) }
                            }
                            .accessibilityIdentifier("chat.gateway.approval.\(request.id).alwaysAllow")
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 8))
                }
                SettingsProposalCards(chatID: chatID)
            }
            .frame(maxWidth: 760, alignment: .leading)
            .padding(.horizontal, 16).padding(.vertical, 20).frame(maxWidth: .infinity)
        }
        .id(chatID)
        .task(id: "\(chatID).\(chat.state?.inputID?.uuidString ?? "").\(isRunning)") {
            turnTimes = (try? model.stores?.agentTurnTimes(chatID: chatID)) ?? [:]
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            // The main window shows these in its header (body); the companion has none.
            if compact {
                VStack(spacing: 0) {
                    if findVisible { findBar(matches: matches) }
                    versionSwitcher
                }
            }
        }
        .background { if compact { findShortcuts(matches: matches) } }
        .focusedSceneValue(\.chatFind, compact ? nil : ChatFindActions(
            open: { findVisible = true; findFocused = true },
            next: { stepFind(1, matches) }, previous: { stepFind(-1, matches) },
            editLast: lastEditableMessage.map { entry in { chat.beginMessageEdit(entry); composerFocusRequest = UUID() } }))
        .onChange(of: chatID) { findVisible = false; findQuery = "" }
        .overlay(alignment: .bottom) {
            VStack(spacing: 6) {
                if chat.chatID == nil, model.workspaceProjects.allSatisfy({ !$0.isVisible }) {
                    Text("Choose a project to send a message.").font(.caption).foregroundStyle(composerMessageColor)
                }
                if chat.sideQuestionVisible {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("Side question").font(.caption.weight(.semibold))
                            if chat.sideQuestionBusy { ProgressView().controlSize(.mini) }
                            Spacer()
                            Button { chat.dismissSideQuestion() } label: { Image(systemName: "xmark") }
                                .buttonStyle(.plain).accessibilityLabel("Dismiss side question")
                                .accessibilityIdentifier("chat.sideQuestion.dismiss")
                        }
                        if let answer = chat.sideQuestionAnswer {
                            ScrollView { ChatMarkdown(text: answer).frame(maxWidth: .infinity, alignment: .leading) }
                                .frame(maxHeight: 180).accessibilityIdentifier("chat.sideQuestion.answer")
                        }
                    }.padding(12).background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
                        .frame(maxWidth: 760).padding(.horizontal, 16)
                        .accessibilityIdentifier("chat.sideQuestion.panel")
                }
                AgentChatComposer(chat: chat, chatID: chatID, canSend: canSend, gitProject: gitProject,
                                  focusRequest: $composerFocusRequest,
                                  heightLimit: max(38, transcriptHeight - (compact ? 100 : 168)), compact: compact,
                                  willSend: { sendScrollRequest = UUID() })
                if composerMessage != nil || !canSend {
                    HStack(spacing: 8) {
                        if let error = composerMessage {
                            Text(error).font(.caption).lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                            if chat.signingIn != nil {
                                ProgressView().controlSize(.mini)
                                Button("Cancel") { chat.cancelSignIn() }
                                    .accessibilityIdentifier("chat.signin.cancel")
                            } else if copilotSetupMessage != nil {
                                Button("Provider Settings") { SettingsNavigation.open(.page(.providers)) }
                            } else if let provider = chat.composerAuthProvider {
                                Button { chat.signIn(provider) } label: {
                                    Text("Sign in")
                                        .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                                        .padding(.horizontal, 10).padding(.vertical, 5)
                                        .background(colorScheme == .dark ? Color.white : Color.black,
                                                    in: RoundedRectangle(cornerRadius: 6))
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("chat.signin")
                            }
                        } else if !canSend {
                            Image(systemName: "archivebox")
                                .accessibilityLabel("Archived")
                                .accessibilityIdentifier("chat.archived.status")
                            Spacer(minLength: 0)
                            Button("Restore") { model.setWorkspaceChatArchived(chatID, archived: false) }
                                .accessibilityIdentifier("chat.restore")
                        }
                    }
                    .foregroundStyle(composerMessageColor)
                    .controlSize(.small).frame(minHeight: 28)
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("chat.error")
                }
            }
            .frame(maxWidth: 760)
            .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 16)
            .frame(maxWidth: .infinity)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { composerHeight = $0 }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { transcriptHeight = $0 }
        .task(id: "\(chatID).\(chat.choice.id)") {
            let account = chat.choice
            await chat.refreshStatus(selectedOnly: true)
            if account.provider == .codex { await chat.refreshCodexUsage(for: account) }
        }
        .task(id: scenePhase == .active && chat.provider == .codex ? chat.choice : nil) {
            let runningChoice = chat.choice
            guard scenePhase == .active, runningChoice.provider == .codex else { return }
            while !Task.isCancelled {
                do { try await Task.sleep(for: ChatModel.usageRefreshInterval) } catch { return }
                await chat.refreshCodexUsage(for: runningChoice)
            }
        }
        .task(id: "\(chatID).\(chat.choice.id).\(chat.signingIn == nil)") { await chat.loadModels() }
    }
    /// Edit in place (#76): Claude forks natively, Codex starts a fresh thread
    /// caught up from the kept messages. Local has no native session to cut.
    private func canEditSent(_ entry: AgentTranscriptEntry) -> Bool {
        entry.provider != .local && entry.kind == "user" && entry.sessionID != nil && chat.chatID != nil
            && !chat.isBusy && !chat.gitBusy && !chat.conversationBusy && !chat.editingQueuedMessage && !chat.editingSentMessage
    }
    private var lastEditableMessage: AgentTranscriptEntry? {
        chat.displayEntries.last { $0.kind == "user" && !$0.displayText.hasPrefix("/") }.flatMap { canEditSent($0) ? $0 : nil }
    }
    private func transcriptRow(_ entry: AgentTranscriptEntry, streaming: Bool,
                               commandFeatured: Bool = false, commandAwaitingApproval: Bool = false) -> some View {
        let fork: (() -> Void)?
        if entry.provider == .claude, entry.kind == "assistant" { fork = { _ = Task { await chat.fork(entry) } } }
        else { fork = nil }
        let edit: (() -> Void)? = canEditSent(entry) ? { chat.beginMessageEdit(entry); composerFocusRequest = UUID() } : nil
        return AgentTranscriptView(entry: entry, streaming: streaming, commandFeatured: commandFeatured,
            commandAwaitingApproval: commandAwaitingApproval, quote: { chat.replyWithQuote(entry, selection: $0); composerFocusRequest = UUID() },
            fork: fork, forkEnabled: !chat.isBusy && !chat.gitBusy && !chat.conversationBusy && entry.sessionID != nil && entry.nativeMessageID.flatMap(UUID.init(uuidString:)) != nil,
            edit: edit, recovery: { action in chat.recover(entry, action: action) },
            recoveryEnabled: !chat.isBusy && !chat.conversationBusy && chat.signingIn == nil && canSend
                && chat.state?.canRecover(entry) == true,
            recoveryError: chat.recoveryErrors[entry.id], autoContinue: chat.autoContinueRow(entry),
            autoContinueChange: { chat.setAutoContinue(entry, option: $0) },
            autoContinueUpdating: chat.isUpdatingAutoContinue(entry))
    }

    private var composerMessageColor: Color {
        colorScheme == .dark ? Color(white: 0.92) : Color(white: 0.12)
    }
    private var composerMessage: String? {
        let stop = chat.state?.currentStoppedTurn
        let deliveredStop = stop?.choice == chat.choice && stop?.delivery != .prepared
        if let provider = chat.selectedSignInProvider, !deliveredStop { return "Sign in to \(provider.displayName)" }
        return copilotSetupMessage ?? chat.error ?? workspaceError ?? outcomeError ?? chat.state?.mcpSetup?.notice
    }
    private var copilotSetupMessage: String? {
        guard chat.provider == .copilot, let status = chat.profileStatuses[chat.choice] else { return nil }
        if !status.installed { return "Install the GitHub Copilot CLI to use this provider." }
        switch status.authentication {
        case .unsupported: return "Update the GitHub Copilot CLI to use this provider."
        case .unavailable: return "GitHub Copilot is unavailable. Check again in Provider Settings."
        default: return nil
        }
    }
    private var outcomeError: String? {
        if chat.state?.showsComposerFailure == true, case .failed(let failure) = chat.state?.outcome {
            return AgentFailure.sendMessage(for: failure, provider: chat.state?.entries.last?.provider ?? chat.provider)
        }
        return nil
    }
    @ViewBuilder private func requestCard(_ request: AgentRequest, index: Int) -> some View {
        switch request.kind {
        case .questions:
            AgentQuestionCard(request: request, index: index) { [owner = chatID] response in
                await chat.respond(chatID: owner, to: request, with: response)
            }
        case .plan:
            AgentPlanCard(request: request, identifier: "chat.request.\(index)") { [owner = chatID] response in
                await chat.respond(chatID: owner, to: request, with: response)
            }
        default:
            AgentApprovalCard(request: request, identifier: "chat.request.\(index)", grantAvailable: chat.canAlwaysAllow(chatID: chatID, request: request), alwaysAllow: { [owner = chatID] in
                await chat.alwaysAllow(chatID: owner, request: request)
            }) { [owner = chatID] response in
                await chat.respond(chatID: owner, to: request, with: response)
            }
        }
    }
    private func planCardShows(_ entry: AgentTranscriptEntry) -> Bool {
        (chat.state?.pendingCards ?? []).contains { request in
            if case .plan = request.kind {
                return entry.nativeMessageID != nil && entry.nativeMessageID == request.scope.itemID
                    && entry.provider == request.scope.session?.provider
            }
            return false
        }
    }

}

/// The overview has a bounded preview. Only an explicit expansion lays out the timeline.
private struct AgentActivityPanel<Row: View>: View {
    let entries: [AgentTranscriptEntry]
    let isLive: Bool
    let isLatest: Bool
    @ViewBuilder var row: (AgentTranscriptEntry, Bool) -> Row
    @State private var showTimeline = false

    var body: some View {
        let tools = entries.filter { $0.kind == "tool" }
        let runningCommand = tools.last { $0.commandTranscript?.status == .running }
        let lastCommand = tools.last { $0.commandTranscript != nil }
        let failedCommand = lastCommand?.commandTranscript?.status == .failed ? lastCommand : nil
        let previewTool = runningCommand ?? failedCommand ?? tools.last
        let commandOutcomes = tools.compactMap(\.commandOutcome)
        let failedCommands = commandOutcomes.count(where: { $0 == .failed })
        let successfulCommands = commandOutcomes.count - failedCommands
        VStack(alignment: .leading, spacing: 6) {
            AgentActivityDisclosure(expanded: $showTimeline) {
                HStack(spacing: 6) {
                    if isLive && isLatest { AgentWorkingLabel() }
                    else { Label("Activity", systemImage: "text.bubble") }
                    Spacer(minLength: 6)
                    if successfulCommands > 0 {
                        Label(successfulCommands == 1 ? "1 command succeeded" : "\(successfulCommands) commands succeeded",
                              systemImage: "checkmark.circle")
                    }
                    if failedCommands > 0 {
                        Label(failedCommands == 1 ? "1 command failed" : "\(failedCommands) commands failed",
                              systemImage: "exclamationmark.circle")
                            .foregroundStyle(.red)
                    }
                    if !tools.isEmpty {
                        Text(tools.count == 1 ? "1 tool call" : "\(tools.count) tool calls")
                    }
                }
            }
            .accessibilityIdentifier("chat.activity.timeline")

            if showTimeline {
                ForEach(AgentActivityStep.group(entries)) { step in
                    AgentActivityStepView(step: step) { entry in
                        row(entry, isLatest && entry.id == previewTool?.id)
                    }
                }
            } else {
                if isLive, let update = entries.last(where: { $0.kind == "assistant" || $0.kind == "thinking" }) {
                    Text(verbatim: AgentActivityStep.preview(update.text))
                        .font(.callout)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                if let tool = previewTool { row(tool, isLatest).id(tool.id) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(Color.teal.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
        .overlay {
            RoundedRectangle(cornerRadius: 8).strokeBorder(Color.teal.opacity(0.24))
                .allowsHitTesting(false)
        }
    }
}

private struct AgentActivityStepView<Row: View>: View {
    let step: AgentActivityStep
    @ViewBuilder var row: (AgentTranscriptEntry) -> Row
    @State private var showDetails = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if step.isToolActivity {
                details
            } else {
                AgentActivityDisclosure(expanded: $showDetails) {
                    Text("Model updates")
                }
                if showDetails {
                    details
                } else {
                    Text(verbatim: step.updatePreview)
                        .font(.callout)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
            }
        }
        .padding(.leading, 12)
    }

    private var details: some View {
        ForEach(step.entries) { entry in row(entry) }
    }
}

struct AgentActivityDisclosure<Label: View>: View {
    @Binding var expanded: Bool
    @ViewBuilder var label: Label

    var body: some View {
        Button {
            expanded.toggle()
        } label: {
            HStack(spacing: 6) {
                Image(systemName: expanded ? "chevron.down" : "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .accessibilityHidden(true)
                label
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .font(.caption)
        .foregroundStyle(.secondary)
        .accessibilityValue(expanded ? "Expanded" : "Collapsed")
    }
}

/// How long a turn took; ticks while it runs.
private struct TurnDurationLabel: View {
    let time: AgentTurnTime
    let running: Bool
    var body: some View {
        Group {
            if running {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    Label("Working for \(AgentTurnTime.text(context.date.timeIntervalSince(time.startedAt)))", systemImage: "timer")
                }
            } else if let end = time.endedAt {
                Label("Worked for \(AgentTurnTime.text(end.timeIntervalSince(time.startedAt)))", systemImage: "timer")
                    .help("Started \(time.startedAt.formatted(date: .omitted, time: .standard)), finished \(end.formatted(date: .omitted, time: .standard))")
            }
        }
        .font(.caption).monospacedDigit().foregroundStyle(.secondary)
        .labelStyle(.titleAndIcon)
        .accessibilityIdentifier("chat.turn.duration")
    }
}

private struct AgentWorkingLabel: View {
    var startedAt: Date? = nil
    var body: some View {
        HStack(spacing: 6) {
            ProgressView().controlSize(.mini).accessibilityHidden(true)
            if let startedAt {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    Text("Working… \(AgentTurnTime.text(context.date.timeIntervalSince(startedAt)))").monospacedDigit()
                }
            } else { Text("Working…") }
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(.secondary)
    }
}

struct ChatGauge: View {
    @Environment(\.colorScheme) private var colorScheme
    let value: Double
    let title: String
    let identifier: String
    var body: some View {
        ZStack {
            Circle().stroke(Color.primary.opacity(0.3), lineWidth: 2)
            Circle().trim(from: 0, to: min(1, max(0, value)))
                .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .butt))
                .rotationEffect(.degrees(-90))
            Text("\(Int(min(1, max(0, value)) * 100))")
                .font(.system(size: 8, weight: .medium, design: .rounded)).monospacedDigit()
                .foregroundStyle(colorScheme == .dark ? Color(white: 0.92) : Color(white: 0.12))
        }.frame(width: 22, height: 22)
            .transaction { $0.animation = nil }
            .accessibilityElement(children: .ignore)
            .help("\(title): \(Int(min(1, max(0, value)) * 100))%")
            .accessibilityLabel(title).accessibilityValue("\(Int(min(1, max(0, value)) * 100)) percent")
            .accessibilityIdentifier(identifier)
    }
}

struct AgentProviderSettingsView: View {
    @Bindable var chat: ChatModel
    @AppStorage(ChatPresentation.preferenceKey, store: AitvarasPreferences.current) private var formattingGuidance = true
    @State private var addingProvider = false
    @State private var editingProfile: AgentProviderProfile?
    @State private var removingProfile: AgentProviderProfile?
    @State private var checkingCopilot = false

    var body: some View {
        Form {
            if let error = chat.profileError { Text(error).foregroundStyle(.orange) }
            Section {
                ForEach(chat.providerProfiles) { profile in providerRow(profile) }
                Button("Add Provider…", systemImage: "plus") { addingProvider = true }
                    .accessibilityIdentifier("chat.settings.addProvider")
            }
            Section("Chat replies") {
                Toggle("Suggest concise formatting and visuals to models", isOn: $formattingGuidance)
            }
        }
        .formStyle(.grouped)
        .task { await chat.refreshStatus() }
        .sheet(isPresented: $addingProvider) { AddProviderSheet(chat: chat) }
        .sheet(item: $editingProfile) { profile in
            ProviderProfileEditor(chat: chat, profile: profile)
        }
        .alert("Remove provider?", isPresented: Binding(get: { removingProfile != nil }, set: { if !$0 { removingProfile = nil } }),
               presenting: removingProfile) { profile in
            Button("Remove", role: .destructive) { chat.removeProvider(profile); removingProfile = nil }
                .disabled(!chat.canRemoveProvider)
            Button("Cancel", role: .cancel) { removingProfile = nil }
        } message: { profile in
            Text("This removes \(profile.name) from the provider picker. Its chats and CLI files stay saved.")
        }
    }

    private func providerRow(_ profile: AgentProviderProfile) -> some View {
        let choice = profile.choice
        let status = chat.profileStatuses[choice]
        return HStack(spacing: 10) {
            Image(systemName: profile.kind.configurationIcon)
                .foregroundStyle(profile.kind.configurationTint)
                .frame(width: 28, height: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(profile.name)
                Text("\(profile.kind.displayName) · \(chat.statusLabel(choice))")
                    .font(.caption).foregroundStyle(.secondary)
                if profile.kind == .local {
                    Text(chat.localProviderDetail).font(.caption).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if let value = chat.profileLimits[choice]?.compactMap(\.utilization).filter(\.isFinite).max() {
                ChatGauge(value: value, title: "Usage", identifier: "chat.settings.gauge.\(choice.id)")
            }
            if chat.signingInChoice == choice {
                ProgressView().controlSize(.small)
                Button("Cancel") { chat.cancelSignIn() }
            } else if profile.kind == .copilot,
                      status?.installed != true || status?.authentication == .unsupported || status?.authentication == .unavailable {
                if status?.authentication != .unavailable {
                    Link(status?.authentication == .unsupported ? "Update CLI" : "Install CLI", destination: copilotCLISetupURL)
                        .accessibilityIdentifier("chat.settings.installCopilot")
                }
                Button("Check again") {
                    checkingCopilot = true
                    Task {
                        defer { checkingCopilot = false }
                        await chat.refreshProfileStatus(choice)
                    }
                }
                .disabled(checkingCopilot)
                .accessibilityIdentifier("chat.settings.checkCopilot")
            } else if profile.kind != .local, status?.installed == true,
                      profile.kind == .copilot ? status?.authentication == .signedOut : status?.authentication != .subscription {
                Button("Sign in") { chat.signIn(choice) }
                    .disabled(chat.signingIn != nil)
                    .accessibilityIdentifier("chat.settings.signIn.\(choice.id)")
            }
            Menu {
                Button("Edit…") { editingProfile = profile }
                if profile.kind != .local, chat.profileStatuses[choice]?.authentication == .subscription {
                    Button("Sign in again…") { chat.signIn(choice) }.disabled(chat.signingIn != nil)
                }
                Button("Move up") { chat.moveProviderProfile(profile, by: -1) }
                    .disabled(chat.providerProfiles.first?.id == profile.id)
                Button("Move down") { chat.moveProviderProfile(profile, by: 1) }
                    .disabled(chat.providerProfiles.last?.id == profile.id)
                Button("Remove…", role: .destructive) { removingProfile = profile }
                    .disabled(!chat.canRemoveProvider)
            } label: { Image(systemName: "ellipsis").accessibilityLabel("Provider options") }
            .menuIndicator(.hidden)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.settings.\(choice.id)")
    }
}

private extension AgentProvider {
    var configurationIcon: String {
        switch self {
        case .claude: "sparkle"
        case .codex: "chevron.left.forwardslash.chevron.right"
        case .copilot: "chevron.left.forwardslash.chevron.right"
        case .local: "desktopcomputer"
        }
    }
    var configurationTint: Color {
        switch self {
        case .claude: .orange
        case .codex: .blue
        case .copilot: .purple
        case .local: .green
        }
    }
    var configurationEfforts: [String] {
        self == .codex ? ["minimal", "low", "medium", "high", "xhigh"] : ["low", "medium", "high", "max"]
    }
}

private let copilotCLISetupURL = URL(string: "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli")!

private struct AddProviderSheet: View {
    @Environment(\.dismiss) private var dismiss
    let chat: ChatModel
    @State private var kind: AgentProvider = .claude
    @State private var name = ""
    @State private var model = ""
    @State private var effort = "medium"
    @State private var usesCLIHome = false

    private var canUseCLIHome: Bool {
        !kind.usesSingleProfile && !chat.allChoices.contains(.init(provider: kind))
    }
    private func alreadyConfigured(_ provider: AgentProvider) -> Bool {
        provider.usesSingleProfile && chat.allChoices.contains(.init(provider: provider))
    }
    private var suggestedName: String {
        let used = Set(chat.providerProfiles.filter { $0.kind == kind }.map(\.name))
        let title = kind.displayName
        if !used.contains(title) { return title }
        var number = 2
        while used.contains("\(title) \(number)") { number += 1 }
        return "\(title) \(number)"
    }
    private var chosenName: String {
        let value = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? suggestedName : value
    }

    var body: some View {
        Form {
            Picker("Provider", selection: $kind) {
                ForEach(AgentProvider.allCases, id: \.self) { value in
                    Label(value.displayName, systemImage: value.configurationIcon).tag(value)
                        .disabled(alreadyConfigured(value))
                }
            }
            .accessibilityIdentifier("chat.settings.providerKind")
            TextField("Name", text: $name, prompt: Text(suggestedName))
                .accessibilityIdentifier("chat.settings.providerName")
            if kind == .copilot {
                LabeledContent("Model", value: "Auto")
                Link("GitHub Copilot CLI setup", destination: copilotCLISetupURL)
            } else {
                TextField("Default model", text: $model, prompt: Text("Provider default"))
            }
            if !kind.usesSingleProfile {
                Picker("Default effort", selection: $effort) {
                    ForEach(kind.configurationEfforts, id: \.self) { Text($0.capitalized).tag($0) }
                }
                if canUseCLIHome {
                    Toggle("Use the default CLI account", isOn: $usesCLIHome)
                        .accessibilityIdentifier("chat.settings.useDefaultCLI")
                        .help("Share the sign-in and history of the default CLI home. Leave this off for a separate account.")
                }
            } else if kind == .local {
                Text("Uses the local models available on this Mac, including Ollama.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let error = chat.profileError { Text(error).foregroundStyle(.orange) }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Add") {
                    let modelID = model.trimmingCharacters(in: .whitespacesAndNewlines)
                    if chat.addProvider(kind, name: chosenName, useExistingCLI: canUseCLIHome && usesCLIHome,
                                        defaultModel: modelID.isEmpty ? nil : modelID,
                                        defaultEffort: kind.usesSingleProfile ? nil : effort) { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .accessibilityIdentifier("chat.settings.confirmAddProvider")
                .disabled(chosenName.count > 80 || alreadyConfigured(kind))
            }
        }
        .padding().frame(width: 420)
        .onChange(of: kind) {
            name = ""
            model = ""
            effort = "medium"
            usesCLIHome = false
        }
    }
}

private struct AgentChatComposer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var chat: ChatModel
    let chatID: UUID
    let canSend: Bool
    let gitProject: Bool
    @Binding var focusRequest: UUID?
    let heightLimit: CGFloat
    let compact: Bool
    let willSend: () -> Void
    @State private var choosingProject = false
    @State private var choosingAttachments = false
    @State private var attachmentTarget: (chatID: UUID, provider: AgentProvider)?
    @State private var completion: AgentComposerTrigger?
    @State private var completionAcceptance = 0
    @State private var showingCompletion = false
    @State private var contentHeight: CGFloat = 38
    @State private var manualHeight: CGFloat?
    @State private var dragStartHeight: CGFloat?

    private let minimumHeight: CGFloat = 38
    private var automaticLimit: CGFloat { compact ? 94 : 136 }
    private var editorHeight: CGFloat {
        min(editorHeightLimit, max(minimumHeight, manualHeight ?? min(contentHeight, automaticLimit)))
    }
    private var editorHeightLimit: CGFloat {
        max(minimumHeight, heightLimit - (chat.messageQueue.messages.isEmpty ? 0 : 115))
    }

    var body: some View {
        VStack(spacing: 5) {
            AgentMessageQueueView(chat: chat)
            if chat.editingSentMessage {
                HStack {
                    Label("Editing an earlier message", systemImage: "pencil").font(.caption)
                        .foregroundStyle(composerMessageColor)
                        .help("Send continues the chat from before this message. Later messages stay readable as an earlier version. Files stay as they are.")
                    Spacer(minLength: 0)
                    Button("New chat instead") { Task { await chat.finishMessageEdit(inPlace: false) } }
                        .buttonStyle(.plain).font(.caption).foregroundStyle(composerMessageColor.opacity(0.78))
                        .disabled(!chat.hasInput)
                        .accessibilityIdentifier("chat.edit.newChat")
                    Button("Cancel") { chat.cancelMessageEdit() }
                        .buttonStyle(.plain)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(composerMessageColor.opacity(0.78))
                        .padding(.horizontal, 6).padding(.vertical, 3)
                        .background(composerMessageColor.opacity(0.07), in: Capsule())
                        .accessibilityIdentifier("chat.edit.cancel")
                }
            }
            if chat.editingQueuedMessage {
                HStack {
                    Label("Editing queued message", systemImage: "pencil").font(.caption)
                        .foregroundStyle(composerMessageColor)
                    Spacer(minLength: 0)
                    Button("Cancel") { Task { await chat.finishQueuedEdit(save: false) } }
                        .buttonStyle(.plain)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(composerMessageColor.opacity(0.78))
                        .padding(.horizontal, 6).padding(.vertical, 3)
                        .background(composerMessageColor.opacity(0.07), in: Capsule())
                        .accessibilityIdentifier("chat.queue.cancelEdit")
                }
            }
            if !chat.composerSelection.attachments.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 6) {
                        ForEach(chat.composerSelection.attachments) { file in
                            HStack(spacing: 4) {
                                if file.kind == .image, let thumbnail = NSImage(data: file.data) {
                                    Image(nsImage: thumbnail).resizable().scaledToFit()
                                        .frame(width: 24, height: 18)
                                        .clipShape(.rect(cornerRadius: 3))
                                        .accessibilityHidden(true)
                                } else {
                                    Image(systemName: file.kind == .image ? "photo" : "doc")
                                }
                                Text(file.name).lineLimit(1).truncationMode(.middle).frame(maxWidth: 160)
                                Button { chat.composerSelection.attachments.removeAll { $0.id == file.id } } label: {
                                    Image(systemName: "xmark")
                                }
                                .buttonStyle(.plain).accessibilityLabel("Remove \(file.name)")
                                .accessibilityIdentifier("chat.attachment.remove.\(file.id)")
                            }
                            .font(.caption).padding(.horizontal, 8).padding(.vertical, 5)
                            .background(.quaternary, in: Capsule())
                            .accessibilityIdentifier("chat.attachment.\(file.id)")
                        }
                    }
                }.scrollIndicators(.hidden).accessibilityIdentifier("chat.attachments")
            }
            VStack(spacing: 5) {
                composerEditor.frame(height: editorHeight)
                ViewThatFits(in: .horizontal) {
                    composerBar(iconOnly: false).frame(minWidth: 560)
                    composerBar(iconOnly: true)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 12)
            .background(colorScheme == .dark ? Color(white: 0.14) : .white,
                        in: RoundedRectangle(cornerRadius: 18))
            .overlay(alignment: .top) { resizeHandle }
            .overlay {
                RoundedRectangle(cornerRadius: 18).strokeBorder(.primary.opacity(0.09))
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .onDrop(of: [.fileURL, .image], isTargeted: nil, perform: receiveAttachments)
        .fileImporter(isPresented: $choosingAttachments, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            defer { attachmentTarget = nil }
            guard case .success(let urls) = result, let target = attachmentTarget else { return }
            Task { for url in urls { await chat.attach(url, chatID: target.chatID, provider: target.provider) } }
        }
        .onChange(of: chatID) { showingCompletion = false; completion = nil }
        .onChange(of: chat.choice) { showingCompletion = false; completion = nil }
        .onChange(of: chat.composerInsertionRevision) { focusRequest = UUID() }
    }

    private var resizeHandle: some View {
        Capsule().fill(Color(nsColor: .labelColor).opacity(0.24))
            .frame(width: 30, height: 3)
            .frame(width: 68, height: 12)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 2, coordinateSpace: .global)
                .onChanged { value in
                    let start = dragStartHeight ?? editorHeight
                    dragStartHeight = start
                    manualHeight = min(editorHeightLimit, max(minimumHeight, start - value.translation.height))
                }
                .onEnded { _ in
                    if manualHeight == minimumHeight { manualHeight = nil }
                    dragStartHeight = nil
                })
            .onTapGesture(count: 2) { manualHeight = nil }
            .help("Drag to resize. Drag down to the minimum or double-click to restore automatic height.")
            .accessibilityElement()
            .accessibilityIdentifier("chat.composer.resize")
            .accessibilityLabel("Composer height")
            .accessibilityValue(manualHeight == nil ? "Automatic, \(Int(editorHeight)) points" : "\(Int(editorHeight)) points")
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: manualHeight = min(editorHeightLimit, editorHeight + 24)
                case .decrement:
                    let height = editorHeight - 24
                    manualHeight = height > minimumHeight ? height : nil
                @unknown default: break
                }
            }
            .accessibilityAction(named: "Reset automatic height") { manualHeight = nil }
    }

    private var composerEditor: some View {
        let hint = chat.composerSelection.command?.argumentPlaceholder(in: chat.draft)
        return ComposerMarkdownEditor(text: chat.draft, enabled: canSend, focusRequest: focusRequest, hint: hint,
            change: { chat.editDraft($0) }, measure: { contentHeight = $0 },
            onReturn: handleReturn, onPaste: pasteAttachments)
            .onChange(of: chat.draft) {
                completion = chat.provider.supportsAttachments ? AgentComposerTrigger.detect(chat.draft) : nil
                showingCompletion = completion != nil
            }
            .popover(isPresented: $showingCompletion, arrowEdge: .top) {
                if let completion {
                    AgentComposerCompletionView(chat: chat, trigger: completion,
                        dismiss: {
                            showingCompletion = false
                            focusRequest = UUID()
                        }, acceptanceRequest: completionAcceptance)
                }
            }
    }

    private func handleReturn(_ modifiers: NSEvent.ModifierFlags, hasMarkdownEdit: Bool) -> Bool {
        let send = modifiers.contains(.command)
        if !send {
            if modifiers.contains(.shift) || modifiers.contains(.option) { return false }
            if showingCompletion { completionAcceptance += 1; return true }
            if hasMarkdownEdit { return false }
        }
        if chat.canSubmit && canSend && chat.hasInput { submit(immediately: send) }
        return true
    }

    private func submit(immediately: Bool = false) {
        if !chat.editingQueuedMessage { willSend() }
        Task { await chat.send(immediately: immediately) }
    }

    private func pasteAttachments(_ pasteboard: NSPasteboard) -> Bool {
        guard canSend, chat.provider.supportsAttachments else { return false }
        let images = ComposerClipboardImage.read(from: pasteboard)
        if !images.isEmpty {
            prepareImages(images)
            return true
        }
        let urls = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        guard !urls.isEmpty else { return false }
        let owner = chat.composerOwnerID
        let provider = chat.provider
        Task { for url in urls.prefix(AgentAttachment.maximumCount) { await chat.attach(url, chatID: owner, provider: provider) } }
        return true
    }

    private func composerBar(iconOnly: Bool) -> some View {
        HStack(spacing: iconOnly ? 4 : 8) {
            HStack(spacing: iconOnly ? 4 : 8) {
                attachButton
                if chat.chatID == nil { projectControl(iconOnly: iconOnly) }
                AgentComposerPicker(chat: chat, iconOnly: iconOnly).disabled(chat.editingQueuedMessage)
                if chat.provider != .copilot {
                    AgentComposerPermissionsControl(chat: chat, iconOnly: iconOnly)
                }
            }
            .offset(y: 4)
            Spacer(minLength: 4)
            composerActions(narrow: iconOnly)
        }
        .controlSize(.small)
    }

    private let actionDiameter: CGFloat = 38

    private func composerActions(narrow: Bool) -> some View {
        let running = chat.state?.isRunning == true
        return HStack(spacing: 8) {
            composerMeters(narrow: narrow)
                .padding(.trailing, 4)
                .offset(y: 4)
            if running {
                if chat.hasInput && sendEnabled { submitButton(diameter: 26) }
                Button { Task { await chat.stop() } } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                        .frame(width: actionDiameter, height: actionDiameter, alignment: .center)
                        .background(colorScheme == .dark ? Color.white : Color.black, in: Circle())
                }
                .buttonStyle(.plain)
                .help("Stop")
                .accessibilityLabel("Stop")
                .accessibilityIdentifier("chat.stop")
            } else {
                submitButton(diameter: actionDiameter)
            }
        }
        .fixedSize()
    }

    private func submitButton(diameter: CGFloat) -> some View {
        let editing = chat.editingQueuedMessage
        let queueing = chat.hasInput && sendEnabled && chat.willQueueMessage && !chat.editingSentMessage
        let label = editing ? "Save queued edit" : chat.editingSentMessage ? "Send edited message" : queueing ? "Queue message" : "Send"
        return Button { submit() } label: {
            Image(systemName: editing ? "checkmark" : queueing ? "tray.and.arrow.down" : "arrow.up")
                .font(.system(size: diameter == actionDiameter ? 18 : 13, weight: .semibold))
                .foregroundStyle(sendEnabled ? Color.white : Color.secondary)
                .frame(width: diameter, height: diameter, alignment: .center)
                .background(sendEnabled ? Color.accentColor : Color.secondary.opacity(0.16), in: Circle())
        }
        .buttonStyle(.plain)
        .disabled(!sendEnabled)
        .help(queueing ? "Queue message (Command–Return to send now)" : label)
        .accessibilityLabel(label)
        .accessibilityIdentifier("chat.composer.send")
    }

    @ViewBuilder private func composerMeters(narrow: Bool) -> some View {
        let windows = chat.composerUsageWindows
        let showsUsage = chat.hasConfiguredProvider && (!windows.isEmpty || chat.provider != .local)
        let canCompact = chat.chatID != nil && (chat.provider == .claude || chat.provider == .codex)
            && chat.state?.isRunning != true && chat.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let context = ComposerContextMeter(usage: chat.currentContextUsage, compact: narrow,
            compactNow: canCompact ? { if let id = chat.chatID { _ = chat.submitText("/compact", chatID: id) } } : nil)
        if narrow {
            VStack(spacing: 0) {
                if showsUsage {
                    ComposerUsageLimits(windows: windows, narrow: true, chat: chat)
                    Rectangle().fill(.primary.opacity(0.18))
                        .frame(height: 1).accessibilityHidden(true)
                }
                context
            }
            .frame(width: 72)
            .compositingGroup()
            .clipShape(Capsule(style: .circular))
        } else {
            HStack(spacing: 8) {
                context
                if showsUsage { ComposerUsageLimits(windows: windows, narrow: false, chat: chat) }
            }
        }
    }

    private func projectControl(iconOnly: Bool) -> some View {
        Button { choosingProject.toggle() } label: {
            ComposerControlLabel(
                title: projectTitle,
                icon: chat.useWorktree ? "arrow.triangle.branch" : "folder",
                iconOnly: iconOnly,
                maximumTitleWidth: 135
            )
        }
        .buttonStyle(.plain)
        .disabled(chat.creatingChat)
        .help(chat.useWorktree ? "\(projectTitle) · new worktree" : projectTitle)
        .accessibilityLabel("Project")
        .accessibilityValue(chat.useWorktree ? "\(projectTitle), new worktree" : projectTitle)
        .accessibilityIdentifier("chat.project")
        .popover(isPresented: $choosingProject, arrowEdge: .top) { projectPicker }
        .onChange(of: chat.composerOwnerID) { choosingProject = false }
    }

    private var projectPicker: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Project").font(.headline)
            let projects = model.workspaceProjects.filter(\.isVisible)
            if !projects.isEmpty {
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(projects) { project in
                            ComposerPickerRow(title: project.title, selected: chat.newProjectID == project.id,
                                              icon: "folder") {
                                chat.newProjectID = project.id
                                choosingProject = false
                            }
                            .accessibilityIdentifier("chat.project.choose.\(project.id)")
                        }
                    }
                }.frame(maxHeight: 180)
            }
            if gitProject {
                Toggle("Use a worktree", systemImage: "arrow.triangle.branch", isOn: $chat.useWorktree)
                    .toggleStyle(.checkbox)
                    .help("Create a separate checkout for this chat when you send the first message.")
                    .accessibilityIdentifier("chat.new.worktree")
            }
            Divider()
            Button("Add project…", systemImage: "plus") {
                choosingProject = false
                model.chooseChatProjectFolder()
            }.buttonStyle(.link)
            if let projectID = chat.newProjectID {
                Button("Project Settings", systemImage: "gearshape") {
                    choosingProject = false
                    SettingsNavigation.open(.project(projectID, section: .general))
                }
                .buttonStyle(.link)
                .accessibilityIdentifier("chat.project.settings")
            }
        }
        .controlSize(.regular)
        .padding(14)
        .frame(width: 275)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.project.options")
    }

    private var sendEnabled: Bool { canSend && chat.canSubmit }
    private var attachButton: some View {
        Button {
            attachmentTarget = (chat.composerOwnerID, chat.provider)
            showingCompletion = false; choosingAttachments = true
        } label: {
            Image(systemName: "paperclip").font(.system(size: 13, weight: .medium))
                .foregroundStyle(composerMessageColor)
                .frame(width: 26, height: 26)
                .background(composerMessageColor.opacity(0.08), in: Circle())
        }
        .buttonStyle(.plain)
        .disabled(!canSend || !chat.provider.supportsAttachments)
        .help("Attach files").accessibilityLabel("Attach files")
        .accessibilityIdentifier("chat.composer.attach")
    }
    private var projectTitle: String {
        model.workspaceProjects.first { $0.id == chat.newProjectID }?.title ?? "Choose project"
    }
    private func receiveAttachments(_ providers: [NSItemProvider]) -> Bool {
        guard canSend, chat.provider.supportsAttachments else { return false }
        let owner = chat.composerOwnerID
        let provider = chat.provider
        for item in providers {
            if item.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                _ = item.loadDataRepresentation(forTypeIdentifier: UTType.fileURL.identifier) { data, _ in
                    guard let data, let url = URL(dataRepresentation: data, relativeTo: nil), url.isFileURL else {
                        Task { @MainActor in chat.attachmentLoadFailed(chatID: owner, provider: provider) }; return
                    }
                    Task { @MainActor in await chat.attach(url, chatID: owner, provider: provider) }
                }
            } else if let type = ComposerClipboardImage.types.first(where: { item.hasItemConformingToTypeIdentifier($0.identifier) })
                ?? (item.hasItemConformingToTypeIdentifier(UTType.image.identifier) ? .image : nil) {
                _ = item.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    guard let data else {
                        Task { @MainActor in chat.attachmentLoadFailed(chatID: owner, provider: provider) }; return
                    }
                    Task { @MainActor in
                        await chat.attachImage(data, chatID: owner, provider: provider)
                    }
                }
            }
        }
        return true
    }
    private func prepareImages(_ images: [Data]) {
        let owner = chat.composerOwnerID
        let provider = chat.provider
        Task {
            for data in images { await chat.attachImage(data, chatID: owner, provider: provider) }
        }
    }
    private var composerMessageColor: Color {
        colorScheme == .dark ? Color(white: 0.92) : Color(white: 0.12)
    }
}

private struct AgentComposerPermissionsControl: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var chat: ChatModel
    let iconOnly: Bool

    @State private var isPresented = false
    @State private var showsIntegrationHelp = false

    private var selection: AgentChatPermissions { chat.permissions }
    private var isFullAccessVisible: Bool {
        selection == .fullAccess || chat.activePermissions == .fullAccess
    }
    private var selectionTitle: String {
        chat.permissionsApplyNextTurn ? "\(title(selection)) from next turn" : title(selection)
    }

    var body: some View {
        let ink = colorScheme == .dark ? Color(white: 0.92) : Color(white: 0.15)
        Button {
            if !isPresented { showsIntegrationHelp = false }
            isPresented.toggle()
        } label: {
            HStack(spacing: 4) {
                if isFullAccessVisible {
                    Image(systemName: "exclamationmark.triangle")
                        .symbolRenderingMode(.monochrome)
                        .foregroundStyle(Color.orange)
                        .frame(width: 16, height: 16)
                        .offset(y: -0.5)
                } else {
                    Image(systemName: symbol).foregroundStyle(ink.opacity(0.72))
                        .frame(width: 16, height: 16)
                }
                if !iconOnly { Text(title(selection)).lineLimit(1) }
                if !iconOnly || chat.permissionsApplyNextTurn {
                    Image(systemName: chat.permissionsApplyNextTurn ? "clock" : "chevron.down")
                        .font(.system(size: 8, weight: .semibold))
                        .foregroundStyle(ink.opacity(0.66))
                }
            }
            .font(.caption)
            .foregroundStyle(ink)
            .padding(.horizontal, iconOnly && !chat.permissionsApplyNextTurn ? 5 : 8)
            .frame(minHeight: 26)
            .background(isFullAccessVisible ? Color.orange.opacity(0.22) : ink.opacity(0.05), in: Capsule())
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(selectionTitle)
        .accessibilityLabel("Permissions")
        .accessibilityValue(selectionTitle)
        .accessibilityIdentifier("chat.mode")
        .disabled(chat.creatingChat)
        .popover(isPresented: $isPresented, arrowEdge: .top) { panel }
        .onChange(of: chat.composerOwnerID) { isPresented = false }
    }

    private var panel: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Chat permissions").font(.headline)
            HStack(spacing: 6) {
                permissionOption("Auto", id: "preset.auto", selected: selection == .auto, icon: "bolt") {
                    chat.permissions = .auto
                }
                permissionOption("Full access", id: "preset.fullAccess", selected: selection == .fullAccess,
                                 icon: "exclamationmark.triangle.fill") {
                    chat.permissions = .fullAccess
                }
                permissionOption("Plan", id: "preset.plan", selected: selection.isPlan, icon: "list.bullet.clipboard") {
                    chat.permissions = .plan
                }
            }
            if isFullAccessVisible {
                Label("Full access permits commands outside the workspace sandbox. Project and safety rules can still require approval.",
                      systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            VStack(alignment: .leading, spacing: 6) {
                Text("Commands").font(.subheadline.weight(.semibold))
                HStack(spacing: 6) {
                    permissionOption("Ask", id: "commands.ask", selected: !selection.isPlan && selection.commands == .ask) {
                        customize { $0.commands = .ask }
                    }
                    permissionOption("Auto (workspace)", id: "commands.auto", selected: !selection.isPlan && selection.commands == .auto) {
                        customize { $0.commands = .auto }
                    }
                    permissionOption("Unrestricted", id: "commands.unrestricted", selected: !selection.isPlan && selection.commands == .unrestricted) {
                        customize { $0.commands = .unrestricted }
                    }
                }
            }.accessibilityElement(children: .contain).accessibilityLabel("Commands")
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 5) {
                    Text("MCP tools").font(.subheadline.weight(.semibold))
                    Button { showsIntegrationHelp.toggle() } label: {
                        Image(systemName: showsIntegrationHelp ? "info.circle.fill" : "info.circle")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .help("About MCP tool permissions")
                    .accessibilityLabel("About MCP tool permissions")
                    .accessibilityValue(showsIntegrationHelp ? "Expanded" : "Collapsed")
                    .accessibilityIdentifier("chat.permissions.mcp.help")
                }
                if showsIntegrationHelp {
                    Text("An MCP integration can give an agent tools from another app. Project and safety rules still apply.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack(spacing: 6) {
                    permissionOption("Ask", id: "mcp.ask", selected: !selection.isPlan && selection.mcp == .ask) {
                        customize { $0.mcp = .ask }
                    }
                    permissionOption("Auto", id: "mcp.auto", selected: !selection.isPlan && selection.mcp == .auto) {
                        customize { $0.mcp = .auto }
                    }
                    permissionOption("Unprompted", id: "mcp.unprompted", selected: !selection.isPlan && selection.mcp == .unprompted) {
                        customize { $0.mcp = .unprompted }
                    }
                }
            }.accessibilityElement(children: .contain).accessibilityLabel("MCP tools")
            Divider()
            providerDetails
        }
        .padding(16)
        .frame(width: 444)
        .controlSize(.regular)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.permissions")
    }

    private func permissionOption(_ label: String, id: String, selected: Bool, icon: String? = nil,
                                  action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                if let icon {
                    Image(systemName: icon)
                        .foregroundStyle(icon == "exclamationmark.triangle.fill" ? Color.orange : Color.primary)
                }
                Text(label)
                if selected {
                    Image(systemName: "checkmark").font(.caption.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                }
            }
            .font(.caption)
            .padding(.horizontal, 8)
            .frame(maxWidth: .infinity, minHeight: 29)
            .background(selected ? Color.accentColor.opacity(0.14) : Color.primary.opacity(0.05),
                        in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("chat.permissions.\(id)")
    }

    private var providerDetails: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(chat.title(chat.choice)).font(.subheadline.weight(.semibold))
            if chat.permissionsApplyNextTurn {
                Label(selectionTitle, systemImage: "clock").foregroundStyle(Color.accentColor)
                if let active = chat.activePermissions {
                    Text("Current turn uses \(title(active)).").foregroundStyle(.secondary)
                }
            }
            if let status = chat.profileStatuses[chat.choice], !status.capabilities.contains(.tools),
               status.installed, status.authentication == .local {
                Text("This Local setup runs without command or MCP tools.").foregroundStyle(.secondary)
            } else {
                Text(commandDetail).foregroundStyle(.secondary)
                Text(mcpDetail).foregroundStyle(.secondary)
            }
            if let status = chat.profileStatuses[chat.choice],
               !status.installed || [.signedOut, .unsupported, .unavailable].contains(status.authentication) {
                Text(chat.statusLabel(chat.choice)).foregroundStyle(.secondary)
            }
        }
        .font(.caption)
        .fixedSize(horizontal: false, vertical: true)
    }

    private var commandDetail: String {
        if selection.isPlan { return "Commands stay read-only during planning." }
        if chat.choice.provider == .local {
            switch selection.commands {
            case .ask: return "Commands run in the workspace sandbox with approval."
            case .auto: return "Commands stay in the workspace sandbox. Recognized outside directories and critical actions require approval."
            case .unrestricted: return "Commands can run outside the workspace sandbox without approval. Network access stays on this Mac."
            }
        }
        if chat.choice.provider == .codex {
            switch selection.commands {
            case .ask: return "Codex applies its approval rules to command execution."
            case .auto: return "Commands stay in the workspace sandbox. Broader access and recognized critical actions require approval."
            case .unrestricted: return "Commands can run outside the workspace sandbox. Codex user and managed rules can still apply."
            }
        }
        switch selection.commands {
        case .ask: return "Command execution requires approval."
        case .auto: return "Commands stay in the workspace sandbox. Broader access and critical actions require approval."
        case .unrestricted: return "Commands can run outside the workspace sandbox without approval."
        }
    }

    private var mcpDetail: String {
        if selection.isPlan { return "Planning limits MCP tools to reads." }
        switch selection.mcp {
        case .ask: return "MCP calls require approval."
        case .auto: return "Asks for critical actions and tools with unclear effects."
        case .unprompted: return "Enabled tools can run without approval where project and safety rules allow."
        }
    }

    private func customize(_ change: (inout AgentChatPermissions) -> Void) {
        var updated = selection.isPlan ? .auto : selection
        change(&updated)
        chat.permissions = updated
    }

    private func title(_ permissions: AgentChatPermissions) -> String {
        if permissions.isPlan { return "Plan" }
        if permissions == .auto { return "Auto" }
        if permissions == .fullAccess { return "Full access" }
        if permissions == .ask { return "Ask" }
        return "Custom"
    }

    private var symbol: String {
        if selection.isPlan { return "list.bullet.clipboard" }
        if selection == .auto { return "bolt" }
        if selection == .ask { return "hand.raised" }
        return "slider.horizontal.3"
    }
}

private struct ProviderProfileEditor: View {
    @Environment(\.dismiss) private var dismiss
    let chat: ChatModel
    @State var profile: AgentProviderProfile
    @State private var models: [AgentModel] = []

    var body: some View {
        Form {
            TextField("Name", text: $profile.name)
            if profile.kind == .copilot {
                LabeledContent("Model", value: "Auto")
            } else if models.isEmpty {
                TextField("Default model", text: $profile.defaultModel)
            } else {
                Picker("Default model", selection: $profile.defaultModel) {
                    let automatic = profile.kind == .local ? "local" : "default"
                    if !models.contains(where: { $0.id == automatic }) { Text("Provider default").tag(automatic) }
                    if profile.defaultModel != automatic, !models.contains(where: { $0.id == profile.defaultModel }) {
                        Text(profile.defaultModel).tag(profile.defaultModel)
                    }
                    ForEach(models, id: \.id) { Text($0.name).tag($0.id) }
                }
            }
            if !profile.kind.usesSingleProfile {
                Picker("Default effort", selection: $profile.defaultEffort) {
                    ForEach(profile.kind.configurationEfforts, id: \.self) { Text($0.capitalized).tag($0) }
                }
            }
            if let error = chat.profileError { Text(error).foregroundStyle(.orange) }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save") { if chat.updateProviderProfile(profile) { dismiss() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(profile.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                              || profile.name.count > 80 || profile.defaultModel.isEmpty)
            }
        }
        .padding().frame(width: 420)
        .task(id: profile.choice) {
            if profile.kind != .copilot { models = await chat.availableModels(for: profile.choice) }
        }
    }
}

private struct AgentWakeBadge: View {
    let manager: AgentSessionManager?
    let chatID: UUID
    @State private var wakes: [AgentPendingWake] = []
    @State private var error: String?

    var body: some View {
        Group {
            if !wakes.isEmpty {
                Menu {
                    ForEach(wakes) { wake in
                        let time = wake.fireAt?.formatted(date: .omitted, time: .shortened) ?? "Running"
                        if wake.transportID == nil, wake.claimedAt == nil {
                            Button("Cancel \(wake.kind.title) · \(time)") {
                                Task {
                                    do { try await manager?.cancelWake(id: wake.id); await refresh() }
                                    catch { self.error = "Could not cancel wake-up." }
                                }
                            }
                        } else {
                            Text("\(wake.kind.title) · \(time) · CLI-owned")
                        }
                    }
                    if let error { Text(error) }
                } label: {
                    Label(label, systemImage: "clock").monospacedDigit()
                }
                .help(wakes.map { wake in
                    "\(wake.kind.title) · \(wake.fireAt?.formatted() ?? "Running") · \(wake.transportID == nil ? "Aitvaras" : "CLI-owned")"
                }.joined(separator: "\n"))
                .accessibilityIdentifier("chat.wakes")
            }
        }
        .task(id: chatID) {
            while !Task.isCancelled {
                await refresh()
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
            }
        }
    }
    private var label: String {
        guard let next = wakes.compactMap(\.fireAt).min() else { return "Wakes" }
        return "Wakes " + next.formatted(date: .omitted, time: .shortened)
    }
    private func refresh() async {
        do { wakes = try await manager?.pendingWakes(chatID: chatID) ?? [] }
        catch { self.error = "Could not read pending wake-ups." }
    }
}

private extension AgentWakeKind {
    var title: String {
        switch self {
        case .wakeup: "Wake-up"
        case .cron: "Scheduled check"
        case .backgroundTask: "Background task"
        case .monitor: "Monitor"
        }
    }
}
