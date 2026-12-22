import AitvarasCore
import AitvarasTokens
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
            case .chat, .mirror, .newChat:
                ChatPane(session: session)
            }
        }
        .overlay(alignment: .bottom) { ErrorBanner(session: session) }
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
        .onChange(of: session.projects.rows.map(\.id)) { _, projects in
            if case .newChat(let project) = session.selection,
               let project, !projects.contains(project) {
                session.select(.newChat(project: nil))
            }
        }
        .sheet(item: $session.pickingFolder) { request in
            FolderPicker(session: session, project: request.project, device: request.device) {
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
