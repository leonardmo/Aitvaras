import AitvarasCore
import AppKit
import SwiftUI

/// Why the app can't start, as its alert shows it.
struct LaunchProblem: Equatable {
    let title: String
    let text: String
    /// The folder with the backup, when there's one worth showing.
    var backups: URL?

    @MainActor
    init(_ error: Error) {
        title = switch error {
        case OpenError.AlreadyRunning: "Aitvaras is already running"
        case OpenError.NewerData: "Your data is from a newer version"
        case OpenError.NoBackup, OpenError.UpdateFailed: "Aitvaras couldn't update your data"
        default: "Aitvaras couldn't start"
        }
        switch error {
        case OpenError.AlreadyRunning(let message), OpenError.NewerData(let message),
             OpenError.NoBackup(let message), OpenError.Failed(let message):
            text = message
        case OpenError.UpdateFailed(let message, let folder):
            text = message
            backups = URL(fileURLWithPath: folder, isDirectory: true)
        default:
            text = AppSession.describe(error)
        }
    }

    /// Shows the alert and returns once it's answered. The app quits next.
    @MainActor
    func show() {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = text
        alert.addButton(withTitle: "Quit")
        if backups != nil {
            alert.addButton(withTitle: "Show Backups in Finder")
        }
        NSApp.activate()
        if alert.runModal() == .alertSecondButtonReturn, let backups {
            NSWorkspace.shared.open(backups)
        }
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
        let content = HStack(spacing: 12) {
            ProgressView().controlSize(.small)
            Text("Updating your data…")
        }
        .padding(24)
        .fixedSize()
        let host = NSHostingController(rootView: content)
        let window = NSWindow(contentViewController: host)
        window.styleMask = [.titled]
        window.title = "Aitvaras"
        window.isReleasedWhenClosed = false
        window.setContentSize(host.view.fittingSize)
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate()
        self.window = window
    }
}
