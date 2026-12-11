import AitvarasCore
import AitvarasTokens
import AppKit
import QuickLook
import SwiftUI

/// A chat: header, transcript, and the composer. For a new chat the
/// transcript is empty and the composer offers the agent; the first Send
/// creates the chat.
struct ChatPane: View {
    let session: AppSession

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let chat = session.openChat {
                // Keyed by the object, not the chat's ID: a chat and its
                // copy share the ID but not the transcript view.
                TranscriptArea(chat: chat)
                    .id(ObjectIdentifier(chat))
            } else {
                emptyTranscript
            }
            if let mirror = openMirror {
                MirrorBar(session: session, mirror: mirror)
            } else if summary?.archived == true, let chat = session.openChat {
                Button("Unarchive chat") { session.setArchived(false, for: chat.id, on: chat.place) }
                    .padding(AitvarasTokens.Space.sm)
            } else {
                Composer(session: session)
            }
        }
        .background(AitvarasTokens.Color.Surface.content)
        .quickLookPreview(Binding(
            get: { session.attachmentPreview },
            set: { session.attachmentPreview = $0 }
        ))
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
        case .activity, .devices: nil
        }
        return session.projects.rows.first { $0.id == id }?.name ?? "General"
    }

    /// The device that built the summary: this Mac for a mirror (its copy
    /// is kept here), else where the open chat runs.
    private var summaryPlace: Place {
        if openMirror != nil { return .mac }
        return session.openChat?.place ?? .mac
    }

    /// " · on <device>" for a chat a paired device runs.
    private var whereSuffix: String {
        if let mirror = openMirror { return " · on \(session.ownerName(of: mirror))" }
        guard let place = session.openChat?.place, place != .mac else { return "" }
        return " · on \(session.name(of: place))"
    }

    private var header: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            if let summary {
                ChatGlyph(chat: summary)
                VStack(alignment: .leading, spacing: 0) {
                    Text(summary.title)
                        .font(.system(size: AitvarasTokens.Text.title3, weight: .semibold))
                        .lineLimit(1)
                        .contentTransition(.opacity)
                        .animation(.easeIn(duration: 0.18), value: summary.title)
                    Text("\(summary.agentTitle) · \(projectName)\(whereSuffix)")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .lineLimit(1)
                }
                ChatLinks(session: session, summary: summary, place: summaryPlace)
            } else {
                Text("New chat")
                    .font(.system(size: AitvarasTokens.Text.title3, weight: .semibold))
                Text(projectName)
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            Spacer()
            if let summary, !summary.sandboxed {
                UnsandboxedBadge()
            }
        }
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .frame(height: AitvarasTokens.Control.heightLg + AitvarasTokens.Space.sm)
    }

    private var emptyTranscript: some View {
        VStack {
            Spacer()
            Text("Ask Claude Code or Codex to do something in \(projectName).")
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            Spacer()
        }
        .frame(maxWidth: .infinity)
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
            .buttonStyle(.link)
            .font(.system(size: AitvarasTokens.Text.footnote))
            .lineLimit(1)
            .help("Open the linked chat")
        } else {
            Label(label == "Continued from" ? "Continued from another chat" : "Continued in another chat",
                  systemImage: icon)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                .lineLimit(1)
                .help("The linked chat isn't on this Mac and no copy of it is kept here")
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
    private var online: Bool { session.isOnline(owner: mirror.owner) }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Image(systemName: "doc.on.doc")
                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            Text(online ? "A copy. \(owner) runs this chat." : "A copy. \(owner) is offline.")
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .lineLimit(1)
            Spacer()
            if online, session.summary(of: mirror.chat.id, on: .device(mirror.owner)) != nil {
                Button("Open on \(owner)") {
                    session.select(.chat(mirror.chat.id, on: .device(mirror.owner)))
                }
                .buttonStyle(.borderedProminent)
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
                .buttonStyle(.borderedProminent)
                .disabled(continuing)
                .help("Start a new chat on this Mac from this copy. The original stays on \(owner); nothing merges.")
            }
        }
        .padding(AitvarasTokens.Space.md)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
        .overlay(
            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg)
                .stroke(AitvarasTokens.Color.Line.border))
        .frame(maxWidth: CGFloat(AitvarasTokens.ChatRatio.composerWidth) * AitvarasTokens.Chat.size * 1.2)
        .padding(AitvarasTokens.Space.lg)
        .frame(maxWidth: .infinity)
    }
}

/// The transcript list with "Jump to latest" while scrolled back.
private struct TranscriptArea: View {
    let chat: OpenChat

    private var follow: TranscriptFollowState { chat.transcript.state }

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            TranscriptListView(controller: chat.transcript)
            if !follow.isFollowing {
                JumpToLatest(newer: follow.newer) { chat.transcript.jumpToLatest() }
                    .padding(AitvarasTokens.Space.lg)
                    .transition(.opacity)
            }
        }
        .animation(AitvarasTokens.Spring.snappy, value: follow.isFollowing)
    }
}

struct TranscriptListView: NSViewRepresentable {
    let controller: TranscriptListController

    func makeNSView(context: Context) -> NSScrollView { controller.scrollView }
    func updateNSView(_ view: NSScrollView, context: Context) {}
}

/// The message field, the agent for a new chat, and Send or Stop.
struct Composer: View {
    let session: AppSession
    @State private var agent: ChatAgent = .claudeCode
    /// The device the user picked for a new chat; `nil` follows the
    /// project's "New chats run on".
    @State private var place: Place?
    /// The device the open chat is about to move to (the Move sheet).
    @State private var moving: Place?
    @State private var sending = false
    @State private var requestingCompaction = false
    @State private var draftMode: ChatMode?
    @State private var settingMode = false
    @FocusState private var focused: Bool

    private var openSummary: ChatSummary? {
        guard let chat = session.openChat else { return nil }
        return session.summary(of: chat.id, on: chat.place)
    }

    private var newChatProject: String? {
        if case .newChat(let project) = session.selection { project } else { nil }
    }

    /// Where a new chat can run (this Mac first); a choice only when the
    /// project has a folder on more than one device.
    private var places: [Place] { session.places(for: newChatProject) }

    /// The chosen place if still offered, else the project's default.
    private var runOn: Place {
        if let place, places.contains(place) { return place }
        return session.defaultPlace(for: newChatProject)
    }

    /// A turn is in progress: Stop is offered, and Send queues the message
    /// (chat.md, "Queue").
    private var isWorking: Bool { openSummary?.state == .running || openSummary?.state == .needsYou }

    /// The chat is on its way to another device: it takes no messages.
    private var isMoving: Bool { openSummary?.state == .moving }

    private var selectedMode: ChatMode? {
        if session.openChat != nil { return openSummary?.mode }
        return draftMode ?? session.projectMode(in: newChatProject, on: runOn)
    }

    private var canChooseMode: Bool {
        if let chat = session.openChat, let summary = openSummary {
            return session.projectMode(in: summary.projectId, on: chat.place) != nil
        }
        return selectedMode != nil
    }

    private var modePicker: some View {
        Picker("Mode", selection: Binding(get: { selectedMode ?? .auto }, set: changeMode)) {
            Text("Ask").tag(ChatMode.ask)
            Text("Auto").tag(ChatMode.auto)
            Text("Full access").tag(ChatMode.fullAccess)
        }
        .labelsHidden()
        .fixedSize()
        .help("Ask confirms edits and commands. Auto lets the agent edit. Full access skips routine approvals.")
        .disabled(selectedMode == nil || sending || settingMode || (isWorking && openSummary?.sandboxed == false))
    }

    private func changeMode(_ mode: ChatMode) {
        guard let chat = session.openChat else {
            draftMode = mode
            return
        }
        settingMode = true
        Task {
            await session.setMode(mode, for: chat)
            settingMode = false
        }
    }

    private var canSend: Bool {
        !sending && !settingMode && !isMoving && !session.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// The open chat's queue and stopped row.
    private var live: TranscriptLive? { session.openChat?.transcript.state.live }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if let chat = session.openChat, let stop = live?.stop, !isWorking {
                StopRow(session: session, chat: chat, stop: stop) { moving = $0 }
            }
            if let queue = live?.queue, !queue.isEmpty {
                QueueStrip(session: session, queue: queue, paused: live?.queuePaused ?? false)
            }
            TextEditor(text: Bindable(session).draft)
                .font(.system(size: AitvarasTokens.Chat.size))
                .scrollContentBackground(.hidden)
                .frame(
                    minHeight: AitvarasTokens.Composer.editorMin,
                    maxHeight: AitvarasTokens.Composer.autoGrowMax)
                .fixedSize(horizontal: false, vertical: true)
                .focused($focused)
                .onKeyPress(.return, phases: .down) { press in
                    // Shift-Return is a new line; Return sends.
                    if press.modifiers.contains(.shift) { return .ignored }
                    send()
                    return .handled
                }
                .overlay(alignment: .topLeading) {
                    if session.draft.isEmpty {
                        Text(isMoving ? "Moving to another device…" : isWorking ? "Queue a message for after this turn" : "Message")
                            .font(.system(size: AitvarasTokens.Chat.size))
                            .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                            .padding(.leading, 5)
                            .allowsHitTesting(false)
                    }
                }
            HStack(spacing: AitvarasTokens.Space.sm) {
                if session.openChat == nil {
                    Picker("Agent", selection: $agent) {
                        Text("Claude Code").tag(ChatAgent.claudeCode)
                        Text("Codex").tag(ChatAgent.codex)
                    }
                    .labelsHidden()
                    .fixedSize()
                    .help("Which agent runs this chat")
                    if places.count > 1 {
                        Picker("Runs on", selection: Binding(get: { runOn }, set: { place = $0 })) {
                            ForEach(places, id: \.self) { place in
                                Text(session.name(of: place)).tag(place)
                            }
                        }
                        .labelsHidden()
                        .fixedSize()
                        .help("Which device runs this chat")
                    } else if runOn != .mac {
                        Label(session.name(of: runOn), systemImage: "server.rack")
                            .font(.system(size: AitvarasTokens.Text.footnote))
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                            .help("The project's folder is on \(session.name(of: runOn)), so the chat runs there")
                    }
                }
                if let chat = session.openChat { deviceChip(chat) }
                if canChooseMode { modePicker }
                Spacer()
                if let chat = session.openChat,
                   let gauge = chat.transcript.state.live.context {
                    contextControls(gauge, for: chat)
                }
                if isWorking {
                    Button {
                        session.stopOpenChat()
                    } label: {
                        Label("Stop", systemImage: "stop.fill")
                    }
                    .keyboardShortcut(".", modifiers: [.command])
                    .help("Stop the agent (⌘.)")
                }
                Button {
                    send()
                } label: {
                    Label(isWorking ? "Queue" : "Send", systemImage: isWorking ? "text.line.last.and.arrowtriangle.forward" : "arrow.up")
                }
                .buttonStyle(.borderedProminent)
                .disabled(!canSend)
                .help(isWorking ? "Queue: it goes out when this turn ends (Return)" : "Send (Return)")
            }
            .controlSize(.regular)
        }
        .padding(AitvarasTokens.Space.md)
        .background(AitvarasTokens.Color.Surface.card, in: .rect(cornerRadius: AitvarasTokens.Radius.lg))
        .overlay(
            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg)
                .stroke(AitvarasTokens.Color.Line.border))
        .frame(maxWidth: CGFloat(AitvarasTokens.ChatRatio.composerWidth) * AitvarasTokens.Chat.size * 1.2)
        .padding(AitvarasTokens.Space.lg)
        .frame(maxWidth: .infinity)
        .onAppear { focused = true }
        .onChange(of: session.selection) {
            draftMode = nil
            focused = true
        }
        .onChange(of: runOn) { draftMode = nil }
        .onChange(of: newChatProject) { place = nil }
        .sheet(item: Binding(get: { moving.map(MoveRequest.init) }, set: { moving = $0?.place })) { request in
            if let chat = session.openChat {
                MoveSheet(session: session, chat: chat, to: request.place) { moving = nil }
            }
        }
    }

    @ViewBuilder
    private func contextControls(_ gauge: ContextGauge, for chat: OpenChat) -> some View {
        if let used = gauge.usedTokens, let window = gauge.windowTokens {
            let fraction = Double(used) / Double(window)
            ProgressView(value: fraction)
                .frame(width: 48)
                .accessibilityLabel("Context used")
                .accessibilityValue(fraction.formatted(.percent))
                .help("\(used.formatted()) of \(window.formatted()) tokens (\(fraction.formatted(.percent)))\nBreakdown not available for \(openSummary?.agentTitle ?? "this agent")")
        }
        if gauge.addedBytes > 0 {
            Text("+\(gauge.addedBytes.formatted()) B")
                .font(.caption.monospacedDigit())
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .help("Prompt text Aitvaras sent since the last context reset, in UTF-8 bytes")
                .accessibilityLabel("Aitvaras sent \(gauge.addedBytes.formatted()) bytes")
        }
        if gauge.canCompact || gauge.compactQueued {
            Button(gauge.compactQueued ? "Compact queued" : "Compact now") {
                requestingCompaction = true
                Task {
                    defer { requestingCompaction = false }
                    await session.compact(chat)
                }
            }
            .disabled(isMoving || gauge.compactQueued || requestingCompaction)
            .help("Ask the agent to compact at the next turn boundary")
        }
    }

    /// Where the open chat runs; choosing another device moves it there.
    @ViewBuilder
    private func deviceChip(_ chat: OpenChat) -> some View {
        let targets = session.moveTargets(from: chat.place)
        Menu {
            Section("Move to") {
                ForEach(targets, id: \.self) { target in
                    Button(session.name(of: target)) { moving = target }
                }
            }
        } label: {
            Label(session.name(of: chat.place), systemImage: chat.place == .mac ? "laptopcomputer" : "server.rack")
        }
        .fixedSize()
        .disabled(targets.isEmpty || isMoving || sending)
        .help(targets.isEmpty
            ? "Runs on \(session.name(of: chat.place)); no other device is online"
            : "Runs on \(session.name(of: chat.place)). Choose another device to move the chat there.")
    }

    private func send() {
        guard canSend else { return }
        let mode = selectedMode
        let message = session.draft
        sending = true
        Task {
            let sent: Bool
            if session.openChat == nil {
                sent = await session.startChat(in: newChatProject, on: runOn, agent: agent, text: message, mode: mode)
            } else {
                sent = await session.send(message)
            }
            // A refused message stays in the field.
            if sent, session.draft == message { session.draft = "" }
            sending = false
        }
    }
}

/// One color and one shape per state (chat.md).
struct ChatStateIcon: View {
    let state: ChatState

    var body: some View {
        switch state {
        case .running:
            Image(systemName: "circle.fill")
                .font(.system(size: AitvarasTokens.Icon.badge))
                .foregroundStyle(AitvarasTokens.Color.State.running)
                .symbolEffect(.pulse)
                .help("Running")
        case .needsYou:
            Image(systemName: "bubble.left.fill")
                .foregroundStyle(AitvarasTokens.Color.State.needsYou)
                .help("Needs you")
        case .finished:
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.finished)
                .help("Finished")
        case .failed:
            Image(systemName: "xmark.octagon.fill")
                .foregroundStyle(AitvarasTokens.Color.State.failed)
                .help("Failed")
        case .stopped:
            Image(systemName: "pause.circle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.stopped)
                .help("Stopped")
        case .moving:
            Image(systemName: "arrow.right.circle.fill")
                .foregroundStyle(AitvarasTokens.Color.State.running)
                .symbolEffect(.pulse)
                .help("Moving to another device")
        case .seen:
            EmptyView()
        }
    }
}

/// Full access in a chat the user started runs without Aitvaras's sandbox;
/// the header always says so (D31).
struct UnsandboxedBadge: View {
    var body: some View {
        Label("Outside the sandbox", systemImage: "lock.open")
            .font(.system(size: AitvarasTokens.Text.footnote, weight: .semibold))
            .foregroundStyle(AitvarasTokens.Color.State.failed)
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .padding(.vertical, AitvarasTokens.Space.xs)
            .background(AitvarasTokens.Color.State.failed.opacity(0.12), in: Capsule())
            .help("Full access: this chat's agent runs with your full access to files and network, without Aitvaras's sandbox. It applies from the next message.")
            .accessibilityLabel("Full access, outside the sandbox")
    }
}
