import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// Why the app can't start, as the launch window says it
/// (launch-and-notices.md, "Problems").
struct LaunchProblem: Equatable {
    let title: String
    let text: String
    /// What failed, as the core said it, for the code well.
    var detail: String?
    /// The folder with the backup, when there's one worth showing.
    var backups: URL?

    @MainActor
    init(_ error: Error) {
        switch error {
        case OpenError.AlreadyRunning:
            title = "Aitvaras is open already"
            text = "Switch to it, or quit it first."
        case OpenError.NewerData(let message):
            title = "Your data is from a newer version"
            text = "Update this Aitvaras to open it."
            detail = message
        case OpenError.NoBackup(let message):
            title = "Aitvaras couldn't back up your data"
            text = message
        case OpenError.UpdateFailed(let message, let folder):
            title = "Aitvaras couldn't update your data"
            // The core says whether the copy was restored or restoring
            // failed too: its first paragraph, the cause below.
            let parts = message.components(separatedBy: "\n\n")
            text = parts[0]
            detail = parts.count > 1 ? parts.dropFirst().joined(separator: "\n\n") : nil
            backups = URL(fileURLWithPath: folder, isDirectory: true)
        case OpenError.Failed(let message):
            title = "Aitvaras couldn't start"
            text = message
        default:
            title = "Aitvaras couldn't start"
            text = AppSession.describe(error)
        }
    }

    /// Shows the window and returns once it's answered. The app quits next.
    @MainActor
    func show() {
        var showBackups = false
        let view = LaunchWindowContent(
            look: .gray, title: title, text: text, detail: detail,
            secondary: backups.map { _ in ("Show Backups in Finder", { showBackups = true; NSApp.stopModal() }) },
            primary: ("Quit", { NSApp.stopModal() }))
        let window = LaunchWindowContent.window(view)
        NSApp.activate()
        NSApp.runModal(for: window)
        window.close()
        if showBackups, let backups { NSWorkspace.shared.open(backups) }
    }
}

/// The launch window (launch-and-notices.md): 360 pt, the sidebar's
/// material over the backdrop, the dragon, a title and what there is to say.
struct LaunchWindowContent: View {
    var look: DragonMark.Look = .ember
    let title: String
    let text: String
    var detail: String?
    var progress = false
    var secondary: (String, () -> Void)?
    var primary: (String, () -> Void)?

    static let width: CGFloat = 360

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.md) {
            DragonMark(size: 64, look: look)
            Text(title)
                .font(.aitvaras(.title3, weight: .semibold))
                .multilineTextAlignment(.center)
            if progress {
                FlowingGradient(moves: Motion.allowsMovement)
                    .frame(height: 4)
                    .clipShape(.capsule)
                    .accessibilityLabel("Updating")
            }
            Text(text)
                .font(.aitvaras(.body))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            if let detail, !detail.isEmpty {
                Text(detail)
                    .font(.aitvaras(.footnote, mono: true))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(AitvarasTokens.Space.sm)
                    .background(AitvarasTokens.Color.Surface.code, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
            }
            if primary != nil || secondary != nil {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    Spacer()
                    if let secondary {
                        Button(secondary.0, action: secondary.1).buttonStyle(.aitvaras(.secondary))
                    }
                    if let primary {
                        Button(primary.0, action: primary.1)
                            .buttonStyle(.aitvaras(.primary))
                            .keyboardShortcut(.defaultAction)
                    }
                }
                .padding(.top, AitvarasTokens.Space.xs)
            }
        }
        .padding(AitvarasTokens.Space.xl)
        .frame(width: Self.width)
        .background { SidebarBackdrop(gradient: Appearance.shared.gradient).ignoresSafeArea() }
    }

    /// A borderless-looking titled window with no buttons, centered.
    @MainActor
    static func window(_ view: LaunchWindowContent) -> NSWindow {
        let host = NSHostingController(rootView: view)
        let window = NSWindow(contentViewController: host)
        window.styleMask = [.titled, .fullSizeContentView]
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.title = "Aitvaras"
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.setContentSize(host.view.fittingSize)
        window.center()
        window.makeKeyAndOrderFront(nil)
        return window
    }
}

/// The small window that says the data is being updated. It shows only if
/// a migration runs and takes a while.
@MainActor
final class UpdateNotice {
    private var task: Task<Void, Never>?
    private(set) var window: NSWindow?

    init(database: URL, after delay: Duration = .seconds(1)) {
        let path = database.path
        task = Task { [weak self] in
            async let waited: Void? = try? Task.sleep(for: delay)
            let needed = await Task.detached { databaseNeedsUpdate(dbPath: path) }.value
            await waited
            guard needed, !Task.isCancelled else { return }
            self?.show()
        }
    }

    func close() {
        task?.cancel()
        task = nil
        window?.close()
        window = nil
    }

    private func show() {
        let window = LaunchWindowContent.window(LaunchWindowContent(
            title: "Updating your data…", text: "Aitvaras saves a copy first. This can take a minute.",
            progress: true))
        NSApp.activate()
        self.window = window
    }
}
