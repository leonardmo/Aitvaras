import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The device a Move goes to, as a sheet item.
struct MoveRequest: Identifiable {
    let place: Place
    var id: Place { place }
}

/// Moving a chat to another device (devices-and-sync.md, "Moving a
/// chat"): what the Move will do, a folder when the target has none, the
/// differences of a linked folder, whether the agent prepares the
/// handover first, and Move or Cancel.
struct MoveSheet: View {
    let session: AppSession
    let chat: OpenChat
    let to: Place
    let done: () -> Void

    @State private var preview: MovePreview?
    @State private var loading = true
    @State private var moving = false
    /// The agent gets one turn to prepare the handover first.
    @State private var prepare = true
    /// The paired device whose folder picker is open.
    @State private var picking: PairedDevice?

    private var target: String { session.name(of: to) }

    private var project: ProjectRow? {
        let id = session.summary(of: chat.id, on: chat.place)?.projectId
        return session.projects.rows.first { $0.id == id }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text("Move this chat to \(target)")
                .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
            content
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { done() }
                    .keyboardShortcut(.cancelAction)
                if let preview, preview.refused == nil, preview.needsFolder == nil {
                    let differs = !(preview.differences.map(isEmpty) ?? true)
                    Button(differs ? "Move Anyway" : preview.afterTurn ? "Move When This Turn Ends" : prepare ? "Prepare and Move" : "Move") {
                        move(anyway: differs)
                    }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(moving)
                }
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .frame(width: 480)
        .task { await load() }
        .sheet(item: $picking) { device in
            if let project {
                FolderPicker(session: session, project: project, device: device) {
                    picking = nil
                    Task { await load() }
                }
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        if loading {
            ProgressView().controlSize(.small)
        } else if let preview {
            if let refused = preview.refused {
                Text(refused)
                    .foregroundStyle(AitvarasTokens.Color.State.failed)
            } else if preview.needsFolder != nil {
                Text("\(target) has no folder for this project yet. Choose one; the chat works there.")
                Button("Choose Folder…") { chooseFolder() }
            } else {
                Text(summary(preview))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if let differences = preview.differences, !isEmpty(differences) {
                    differencesView(differences)
                }
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                    Toggle("Let the agent prepare the handover", isOn: $prepare)
                    Text("The agent first gets one turn to commit, push or note what \(target) needs. If that turn fails or you stop it, the chat stays here.")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if preview.afterTurn {
                    Text(prepare
                         ? "A turn is running. When it ends, the agent prepares, then the chat moves."
                         : "A turn is running. The chat moves when it ends.")
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
        } else {
            Text("Couldn't check the Move.")
                .foregroundStyle(AitvarasTokens.Color.State.failed)
        }
    }

    private func summary(_ preview: MovePreview) -> String {
        let folder = preview.folder.map { " It works in \($0) there." } ?? ""
        switch preview.storage {
        case .git:
            return "The branch and uncommitted changes travel with the chat; ignored files stay here.\(folder)"
        case .oneDevice:
            return "The chat continues on \(target).\(folder)"
        case .linkedFolder, nil:
            return "The files are already on both devices; only the chat moves.\(folder)"
        }
    }

    private func differencesView(_ differences: FolderDifferences) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            Text("The folders differ: \(differences.differ) changed, \(differences.missingOnTarget) missing on \(target), \(differences.onlyOnTarget) only there. The agent is told which.")
                .foregroundStyle(AitvarasTokens.Color.State.needsYou)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(differences.paths.prefix(8), id: \.self) { path in
                Text(path)
                    .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
    }

    private func isEmpty(_ differences: FolderDifferences) -> Bool {
        differences.differ == 0 && differences.missingOnTarget == 0 && differences.onlyOnTarget == 0
    }

    private func load() async {
        loading = true
        preview = await session.previewMove(chat, to: to)
        loading = false
    }

    private func chooseFolder() {
        guard let project else { return }
        switch to {
        case .mac:
            let panel = NSOpenPanel()
            panel.canChooseDirectories = true
            panel.canChooseFiles = false
            panel.allowsMultipleSelection = false
            panel.prompt = "Choose"
            panel.message = "The chat works in this folder on this Mac."
            guard panel.runModal() == .OK, let url = panel.url else { return }
            session.setFolder(url, for: project.id)
            Task {
                try? await Task.sleep(for: .milliseconds(200))
                await load()
            }
        case .device(let id):
            picking = session.device(id)
        }
    }

    private func move(anyway: Bool) {
        moving = true
        Task {
            _ = await session.moveChat(chat, to: to, moveAnyway: anyway, prepare: prepare)
            moving = false
            done()
        }
    }
}
