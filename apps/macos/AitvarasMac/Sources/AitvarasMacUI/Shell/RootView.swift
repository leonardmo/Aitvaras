import AitvarasCore
import AitvarasTokens
import QuickLook
import SwiftUI

/// The window: the sidebar, and beside it a chat, the activity log, the
/// Memory page, the devices or the settings.
public struct RootView: View {
    @Bindable var session: AppSession
    let appearance: Appearance

    init(session: AppSession, appearance: Appearance = .shared) {
        self.session = session
        self.appearance = appearance
    }

    public var body: some View {
        let sidebar = SidebarView(session: session, appearance: appearance)
        WindowShell(appearance: appearance) {
            sidebar
        } rail: {
            sidebar.rail
        } list: {
            sidebar.list
        } content: {
            switch session.selection {
            case .activity:
                ActivityPane(session: session)
            case .memory:
                MemoryPane(session: session, model: session.memory)
            case .devices, .settings:
                SettingsPane(session: session)
            case .newProject:
                if let draft = session.projectDraft { ProjectPage(session: session, content: .new(draft)) }
            case .project(let id):
                if let project = session.projects.rows.first(where: { $0.id == id }) {
                    ProjectPage(session: session, content: .existing(project))
                }
            case .chat, .mirror, .newChat, .newSubchat:
                ChatPane(session: session)
            }
        }
        .overlay(alignment: .bottom) { ErrorBanner(session: session) }
        .quickLookPreview($session.filePreview)
        .overlay {
            if session.search.presented {
                QuickSearch(finder: session.search, model: sidebar.model) { session.openMatch($0, seq: $1) }
                    .transition(.opacity)
            }
        }
        .animation(.timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.fast),
                   value: session.search.presented)
        .sheet(item: $session.deviceKeyNotice) { notice in
            DeviceKeyDialog(
                notice: notice,
                proceed: { Task { await session.continueWithDeviceKey() } },
                later: session.postponeDeviceKey)
        }
        .sheet(item: $session.projectDeletion) { card in
            ProjectDeletionDialog(
                card: card, answering: session.answeringProjectDeletion,
                answer: { session.answerProjectDeletion(card, approve: $0) })
        }
        .sheet(item: $session.chatDeletion) { chat in
            if let deletion = session.deletion(of: chat) {
                ChatDeletionDialog(
                    deletion: deletion, cancel: { session.chatDeletion = nil },
                    delete: { Task { await session.delete(chat, stop: deletion.stops) } })
            } else {
                // Another device deleted it meanwhile.
                Color.clear.onAppear { session.chatDeletion = nil }
            }
        }
        .onChange(of: session.projects.rows.map(\.id)) { _, projects in
            switch session.selection {
            case .newChat(let project?) where !projects.contains(project),
                 .project(let project) where !projects.contains(project):
                session.select(.newChat(project: nil))
            default: break
            }
        }
        .sheet(item: $session.addingAgent) { AddAgentSheet(session: session, place: $0.place) }
        .sheet(item: $session.viewingFiles) { request in
            ProjectFilesSheet(session: session, request: request) { session.viewingFiles = nil }
        }
        .sheet(item: $session.pickingFolder) { request in
            FolderPicker(session: session, request: request) {
                session.pickingFolder = nil
            }
        }
    }
}

struct ErrorBanner: View {
    @Bindable var session: AppSession

    var body: some View {
        if let message = session.lastError {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(AitvarasTokens.Color.State.failed)
                Text(message)
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
                Button("Dismiss") { session.lastError = nil }
                    .buttonStyle(.aitvaras(.plain, size: .sm))
            }
            .font(.aitvaras(.body))
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.sm)
            .glassPanel(radius: AitvarasTokens.Radius.lg)
            .padding(AitvarasTokens.Space.lg)
            .transition(.opacity)
        }
    }
}
