import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The window: projects in the sidebar; waiting cards and the activity log
/// in the content area.
public struct RootView: View {
    let session: AppSession

    public init(session: AppSession) {
        self.session = session
    }

    public var body: some View {
        NavigationSplitView {
            SidebarView(session: session)
                .navigationSplitViewColumnWidth(
                    min: AitvarasTokens.Layout.sidebarWidthMin,
                    ideal: AitvarasTokens.Layout.sidebarWidth,
                    max: AitvarasTokens.Layout.sidebarWidth * 1.5)
        } detail: {
            if session.selection == .devices {
                DevicesPane(session: session)
            } else if session.selection == .activity {
                VStack(spacing: 0) {
                    if !session.allApprovals.isEmpty {
                        ApprovalCardsView(session: session)
                        Divider()
                    }
                    ActivityPane(session: session)
                }
                .background(AitvarasTokens.Color.Surface.content)
                .toolbar { DemoToolbar(session: session) }
            } else {
                ChatPane(session: session)
            }
        }
        .overlay(alignment: .bottom) { ErrorBanner(session: session) }
    }
}

/// Buttons that drive the fake tools until real agents exist.
struct DemoToolbar: ToolbarContent {
    let session: AppSession

    var body: some ToolbarContent {
        ToolbarItemGroup {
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
                Label("Demo", systemImage: "wand.and.stars")
            }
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
