import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The window: the sidebar, and beside it a chat, the activity log or the
/// devices.
public struct RootView: View {
    @Bindable var session: AppSession
    let appearance: Appearance
    let openSettings: () -> Void

    init(session: AppSession, appearance: Appearance = .shared, openSettings: @escaping () -> Void = {}) {
        self.session = session
        self.appearance = appearance
        self.openSettings = openSettings
    }

    public var body: some View {
        WindowShell(appearance: appearance) {
            SidebarView(session: session, appearance: appearance, openSettings: openSettings)
        } content: {
            switch session.selection {
            case .devices:
                DevicesPane(session: session)
            case .activity:
                ActivityPane(session: session)
            case .chat, .mirror, .newChat:
                ChatPane(session: session)
            }
        }
        .overlay(alignment: .bottom) { ErrorBanner(session: session) }
        .sheet(item: $session.pickingFolder) { request in
            FolderPicker(session: session, project: request.project, device: request.device) {
                session.pickingFolder = nil
            }
        }
    }
}

/// Buttons that drive the fake tools until real agents exist.
struct DemoMenu: View {
    let session: AppSession

    var body: some View {
        Group {
            Menu {
                Button("Ask to write a note") { session.runDemo(.writeNote) }
                ForEach(session.projects.rows, id: \.id) { project in
                    Button("Ask to write a note in \(project.name)") {
                        session.runDemo(.writeNote, project: project)
                    }
                }
                Divider()
                Button("Tidy a folder (runs at once)") { session.runDemo(.tidy) }
                Button("Look around (not logged)") { session.runDemo(.look) }
                Divider()
                Button("Add 1,000 entries") { session.seedDemo(entries: 1_000) }
                Button("Add 100,000 entries") { session.seedDemo(entries: 100_000) }
            } label: {
                Chip(text: "Demo", symbol: "wand.and.stars", opensMenu: true)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Try the policy with fake tools")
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
                    .buttonStyle(.plain)
                    .foregroundStyle(AitvarasTokens.Color.Text.link)
            }
            .font(.system(size: AitvarasTokens.Text.body))
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.sm)
            .background(.regularMaterial, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
            .padding(AitvarasTokens.Space.lg)
            .transition(.opacity)
        }
    }
}
