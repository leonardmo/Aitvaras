import AitvarasCore
import AitvarasTokens
import SwiftUI

extension PairedDevice: Identifiable {}

/// Picks a project's folder on a paired device (projects.md, "Storage
/// modes"): browses that device's folders over the mesh, limited to what
/// its service user can read. The default is `~/Aitvaras/Projects/<name>`.
struct FolderPicker: View {
    let session: AppSession
    let project: ProjectRow
    let device: PairedDevice
    let done: () -> Void

    @State private var listing: FolderListing?
    @State private var selected: String?
    @State private var hidden = false
    @State private var loading = false

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text("Folder for \(project.name) on \(device.name)")
                .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
            HStack(spacing: AitvarasTokens.Space.sm) {
                Button {
                    open(listing?.parent)
                } label: {
                    Image(systemName: "chevron.up")
                }
                .disabled(listing?.parent == nil || loading)
                .help("Up one folder")
                Button {
                    open(listing?.home)
                } label: {
                    Image(systemName: "house")
                }
                .disabled(listing == nil || loading)
                .help("Home folder")
                Text(listing?.path ?? "…")
                    .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .textSelection(.enabled)
                Spacer()
                Toggle("Hidden folders", isOn: $hidden)
                    .toggleStyle(.checkbox)
                    .onChange(of: hidden) { open(listing?.path) }
            }

            List(selection: $selected) {
                ForEach(listing?.folders ?? [], id: \.path) { folder in
                    HStack(spacing: AitvarasTokens.Space.sm) {
                        Image(systemName: "folder")
                        Text(folder.name)
                        if folder.isGit {
                            Text("git")
                                .font(.system(size: AitvarasTokens.Text.footnote))
                                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                        }
                    }
                    .tag(folder.path)
                    .contentShape(.rect)
                    .onTapGesture(count: 2) { open(folder.path) }
                }
            }
            .frame(minHeight: 260)
            .overlay {
                if let listing, listing.folders.isEmpty {
                    Text("No folders here")
                        .foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                }
            }
            if listing?.truncated == true {
                Text("Only the first folders are shown.")
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }

            HStack(spacing: AitvarasTokens.Space.sm) {
                Button("Use the Default Folder") {
                    session.createDefaultFolder(for: project.id, on: device)
                    done()
                }
                .help("~/Aitvaras/Projects/\(project.name) on \(device.name), created if missing (numbered if another project uses it)")
                Spacer()
                Button("Cancel", role: .cancel) { done() }
                    .keyboardShortcut(.cancelAction)
                Button(selected == nil ? "Use This Folder" : "Use Selected Folder") {
                    guard let path = selected ?? listing?.path else { return }
                    session.setFolder(path, for: project.id, on: .device(device.id))
                    done()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(listing == nil)
            }
        }
        .padding(AitvarasTokens.Space.lg)
        .frame(width: 560)
        .task { open(device.folder(for: project.id)) }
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
