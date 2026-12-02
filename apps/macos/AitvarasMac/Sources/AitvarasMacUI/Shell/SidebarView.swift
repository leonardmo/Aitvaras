import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Projects as folders (shell-and-sidebar.md). Chats come with the agents;
/// for now a folder is only its name.
struct SidebarView: View {
    let session: AppSession
    @State private var naming = false
    @State private var newName = ""

    var body: some View {
        VStack(spacing: 0) {
            List {
                Section("Projects") {
                    if session.projects.rows.isEmpty {
                        Text("No projects yet")
                            .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                    }
                    ForEach(session.projects.rows, id: \.id) { project in
                        Label(project.name, systemImage: "folder")
                            .frame(height: AitvarasTokens.Layout.rowHeight)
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
    }
}
