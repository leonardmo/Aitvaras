import AitvarasCore
import AitvarasTokens
import SwiftUI

extension PairedDevice: Identifiable {}

/// Picks a project's folder on a paired device (projects.md, "Storage
/// modes"): browses that device's folders over the mesh, limited to what
/// its service user can read. The default is `~/Aitvaras/Projects/<name>`.
struct FolderPicker: View {
    let session: AppSession
    let request: FolderRequest
    let done: () -> Void

    private var device: PairedDevice { request.device }

    @State private var listing: FolderListing?
    @State private var selected: String?
    @State private var hidden = false
    @State private var loading = false
    /// The path field; Return opens what's typed.
    @State private var typed = ""

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.xxs) {
                Text("Folder for \(request.name)")
                    .font(.aitvaras(.title3, weight: .semibold))
                Text("On \(device.name)")
                    .font(.aitvaras(.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            HStack(spacing: AitvarasTokens.Space.sm) {
                Button { open(listing?.parent) } label: { Image(systemName: "arrow.up") }
                    .buttonStyle(.aitvaras(.secondary, size: .md, shape: .icon))
                    .disabled(listing?.parent == nil || loading)
                    .help("Up")
                    .accessibilityLabel("Up")
                TextField("Path", text: $typed)
                    .textFieldStyle(.roundedBorder)
                    .font(.aitvaras(.footnote, mono: true))
                    .onSubmit { open(typed) }
            }
            List(selection: $selected) {
                ForEach(listing?.folders ?? [], id: \.path) { folder in
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        Image(systemName: "folder")
                            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        Text(folder.name)
                        if folder.isGit {
                            Label("git", systemImage: "arrow.triangle.branch")
                                .font(.aitvaras(.caption, weight: .medium))
                                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                .padding(.horizontal, AitvarasTokens.Space.s)
                                .padding(.vertical, AitvarasTokens.Space.xxs)
                                .background(AitvarasTokens.Color.Fill.secondary, in: .capsule)
                        }
                        Spacer()
                        Button { open(folder.path) } label: {
                            Image(systemName: "chevron.right")
                                .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                        }
                        .buttonStyle(.plain)
                        .help("Open")
                        .accessibilityLabel("Open \(folder.name)")
                    }
                    .tag(folder.path)
                    .contentShape(.rect)
                    .onTapGesture(count: 2) { open(folder.path) }
                }
            }
            .listStyle(.bordered)
            .frame(minHeight: 260)
            .overlay {
                if let listing, listing.folders.isEmpty {
                    Text("No folders here")
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                }
            }
            HStack {
                Toggle("Show Hidden Folders", isOn: $hidden)
                    .toggleStyle(.aitvaras)
                    .onChange(of: hidden) { open(listing?.path) }
                Spacer()
                if listing?.truncated == true {
                    Text("Only the first folders are shown.")
                        .font(.aitvaras(.footnote))
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .font(.aitvaras(.footnote))

            HStack(spacing: AitvarasTokens.Space.sm) {
                Button("Use Default") {
                    request.choose(nil, false)
                    done()
                }
                .buttonStyle(.aitvaras(.plain))
                .help("~/Aitvaras/Projects/\(request.name), created if missing")
                Spacer()
                Button("Cancel") { done() }
                    .buttonStyle(.aitvaras(.secondary))
                    .keyboardShortcut(.cancelAction)
                Button("Use “\(chosenName)”") {
                    guard let path = selected ?? listing?.path else { return }
                    request.choose(path, isGit(path))
                    done()
                }
                .buttonStyle(.aitvaras(.primary))
                .keyboardShortcut(.defaultAction)
                .disabled(listing == nil)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: 460)
        .task { open(request.start) }
        .onChange(of: listing?.path) { typed = listing?.path ?? "" }
    }

    /// The folder Use takes: the selected one, else the one open.
    private var chosenName: String {
        guard let path = selected ?? listing?.path else { return "Folder" }
        return (path as NSString).lastPathComponent
    }

    private func isGit(_ path: String) -> Bool {
        listing?.path == path ? listing?.isGit ?? false : listing?.folders.first { $0.path == path }?.isGit ?? false
    }

    private func open(_ path: String?) {
        loading = true
        Task {
            let next = await session.listFolder(path, on: .device(device.id), hidden: hidden)
            // A folder that's gone or unreadable: start from home instead.
            if let next {
                listing = next
            } else if listing == nil, path != nil {
                listing = await session.listFolder(nil, on: .device(device.id), hidden: hidden)
            }
            selected = nil
            loading = false
        }
    }
}
