import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A project's folder on the device it lives on, to look at.
struct FilesRequest: Identifiable {
    let project: String
    /// The project's name.
    let name: String
    let device: PairedDevice
    var id: String { "\(device.id)/\(project)" }
}

extension ProjectFile {
    /// Size and date; a folder has neither.
    var detail: String {
        guard !isFolder else { return "" }
        let date = Date(timeIntervalSince1970: Double(modifiedMs) / 1000)
        return "\(Int64(clamping: bytes).formatted(.byteCount(style: .file))), \(date.formatted(date: .abbreviated, time: .shortened))"
    }
}

/// Where a path inside a project's folder leads up to; `nil` at the folder
/// itself, where the way up ends.
func projectFolderAbove(_ path: String) -> String? {
    guard !path.isEmpty else { return nil }
    return path.split(separator: "/").dropLast().joined(separator: "/")
}

/// Looks through a project's files on another device and opens one as a
/// read-only copy (pages.md, "View Files"). Nothing here changes a file.
struct ProjectFilesSheet: View {
    let session: AppSession
    let request: FilesRequest
    let done: () -> Void

    /// Inside the project's folder; empty is the folder itself.
    @State private var path = ""
    @State private var files: ProjectFiles?

    /// `listed`: what the folder holds, where it is known already.
    init(session: AppSession, request: FilesRequest, listed: ProjectFiles? = nil, done: @escaping () -> Void) {
        (self.session, self.request, self.done) = (session, request, done)
        _files = State(initialValue: listed)
    }

    /// In the core's words, in the list's place.
    @State private var problem: String?
    @State private var hidden = false
    /// The file being fetched.
    @State private var opening: String?
    /// What came of sending one on.
    @State private var sent: String?
    @State private var preview: URL?

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Files of \(request.name)")
                    .font(.aitvaras(.title3, weight: .semibold))
                Text("On \(request.device.name)")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Button { if let up = projectFolderAbove(path) { open(up) } } label: { Image(systemName: "arrow.up") }
                    .buttonStyle(.aitvaras(.secondary, size: .md, shape: .icon))
                    .disabled(path.isEmpty)
                    .help("Up")
                    .accessibilityLabel("Up")
                Text(path.isEmpty ? request.name : "\(request.name)/\(path)")
                    .font(.aitvaras(.footnote, mono: true))
                    .lineLimit(1)
                    .truncationMode(.head)
            }
            List {
                ForEach(files?.entries ?? [], id: \.path) { file in
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        Image(systemName: file.isFolder ? "folder" : "doc")
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        Text(file.name)
                            .lineLimit(1)
                        Spacer()
                        if opening == file.path {
                            ProgressView().controlSize(.small)
                        } else if file.isFolder {
                            Image(systemName: "chevron.right")
                                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                        } else {
                            Text(file.detail)
                                .font(.aitvaras(.footnote))
                                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        }
                    }
                    .contentShape(.rect)
                    .onTapGesture { file.isFolder ? open(file.path) : view(file) }
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isButton)
                    .contextMenu {
                        if !file.isFolder { SendToDeviceMenu(session: session) { send(file, to: $0) } }
                    }
                }
            }
            .listStyle(.bordered)
            .frame(minHeight: AitvarasTokens.Layout.rowHeight * 10)
            .overlay {
                if let problem {
                    Text(problem)
                        .multilineTextAlignment(.center)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        .padding(AitvarasTokens.Space.lg)
                } else if let files, files.entries.isEmpty {
                    Text("No files here")
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                } else if files == nil {
                    ProgressView().controlSize(.small)
                }
            }
            HStack {
                Toggle("Show Hidden Files", isOn: $hidden)
                    .toggleStyle(.aitvaras)
                    .onChange(of: hidden) { open(path) }
                Spacer()
                if let sent {
                    Text(verbatim: sent)
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                } else if files?.truncated == true {
                    Text("Only the first files are shown.")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .font(.aitvaras(.footnote))
            HStack {
                Spacer()
                Button("Done") { done() }
                    .buttonStyle(.aitvaras(.primary))
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: AitvarasTokens.Layout.contentMinWidth)
        .task { if files == nil { open("") } }
        .quickLookPreview($preview)
    }

    private func open(_ folder: String) {
        Task {
            do {
                let listed = try await request.device.remote.listProjectFiles(
                    projectId: request.project, path: folder, hidden: hidden)
                (path, files, problem) = (folder, listed, nil)
            } catch {
                (path, files, problem) = (folder, ProjectFiles(entries: [], truncated: false), AppSession.describe(error))
            }
        }
    }

    /// It comes here first: this Mac is what sends it on.
    private func send(_ file: ProjectFile, to device: PairedDevice) {
        guard opening == nil else { return }
        opening = file.path
        Task {
            do {
                let copy = try await request.device.remote.openProjectFile(projectId: request.project, path: file.path)
                sent = await session.send(URL(fileURLWithPath: copy), to: device)
            } catch {
                session.lastError = AppSession.describe(error)
            }
            opening = nil
        }
    }

    private func view(_ file: ProjectFile) {
        guard opening == nil else { return }
        opening = file.path
        Task {
            do {
                let copy = try await request.device.remote.openProjectFile(projectId: request.project, path: file.path)
                preview = URL(fileURLWithPath: copy)
            } catch {
                session.lastError = AppSession.describe(error)
            }
            opening = nil
        }
    }
}
