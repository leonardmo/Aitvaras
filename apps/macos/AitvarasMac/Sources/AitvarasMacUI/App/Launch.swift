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
    /// Whether the same version can get further on another try.
    var canTryAgain = true

    @MainActor
    init(_ error: Error) {
        let message: String
        switch error {
        case OpenError.AlreadyRunning:
            title = "Aitvaras is open already"
            text = "Switch to it, or quit it first."
            return
        case OpenError.NewerData(let newer):
            title = "Your data is from a newer version"
            text = newer
            canTryAgain = false
            return
        case OpenError.NoBackup(let failed):
            title = "Aitvaras couldn't back up your data"
            message = failed
        case OpenError.UpdateFailed(let failed, let folder):
            title = "Aitvaras couldn't update your data"
            message = failed
            backups = URL(fileURLWithPath: folder, isDirectory: true)
        case OpenError.Failed(let failed):
            title = "Aitvaras couldn't start"
            message = failed
        default:
            title = "Aitvaras couldn't start"
            message = AppSession.describe(error)
        }
        // The core's first paragraph is the sentence for the user (whether
        // the copy was restored, say), the cause is below it.
        let parts = message.components(separatedBy: "\n\n")
        text = parts[0]
        detail = parts.count > 1 ? parts.dropFirst().joined(separator: "\n\n") : nil
    }
}

/// The one small window before the main one: updating, what went wrong, and
/// trying again. Never closes the app by itself.
@MainActor
final class LaunchWindow {
    enum Answer { case tryAgain, quit }

    private(set) var window: NSWindow?
    private var answered: ((Answer) -> Void)?
    var isAsking: Bool { answered != nil }
    /// How long a new try shows at least.
    private let tryingShows: Duration

    init(tryingShows: Duration = .milliseconds(500)) {
        self.tryingShows = tryingShows
    }

    /// Runs `open` until it works or the user quits (`nil`).
    func open<T>(_ open: () async throws -> T) async -> T? {
        while true {
            do {
                return try await open()
            } catch {
                guard await ask(LaunchProblem(error)) == .tryAgain else { return nil }
                show(.tryingAgain)
                try? await Task.sleep(for: tryingShows)
            }
        }
    }

    /// Shows `problem` and waits for a button.
    private func ask(_ problem: LaunchProblem) async -> Answer {
        show(.problem(problem) { [weak self] in self?.answer($0) })
        return await withCheckedContinuation { waiting in
            answered = { waiting.resume(returning: $0) }
        }
    }

    /// What a button does; a second click does nothing.
    func answer(_ answer: Answer) {
        let answered = answered
        self.answered = nil
        answered?(answer)
    }

    func show(_ content: LaunchWindowContent) {
        if let window, let host = window.contentViewController as? NSHostingController<LaunchWindowContent> {
            host.rootView = content
            window.setContentSize(host.view.fittingSize)
            window.center()
        } else {
            window = LaunchWindowContent.window(content)
        }
        NSApp.activate()
    }

    func close() {
        window?.close()
        window = nil
    }
}

extension LaunchWindowContent {
    static var updating: Self {
        Self(title: "Updating your data…", text: "Aitvaras saves a copy first. This can take a minute.", progress: true)
    }

    static var tryingAgain: Self { Self(title: "Opening Aitvaras…", progress: true) }

    @MainActor
    static func problem(_ problem: LaunchProblem, answer: @escaping (LaunchWindow.Answer) -> Void) -> Self {
        let quit = ("Quit", { answer(.quit) })
        return Self(
            look: .gray, title: problem.title, text: problem.text, detail: problem.detail,
            link: problem.backups.map { folder in
                ("Show Backups in Finder", { _ = NSWorkspace.shared.open(folder) })
            },
            secondary: problem.canTryAgain ? quit : nil,
            primary: problem.canTryAgain ? ("Try Again", { answer(.tryAgain) }) : quit)
    }
}

/// The launch window (launch-and-notices.md): 360 pt, the sidebar's
/// material over the backdrop, the dragon, a title and what there is to say.
struct LaunchWindowContent: View {
    var look: DragonMark.Look = .ember
    let title: String
    var text = ""
    var detail: String?
    var progress = false
    /// A plain button under the details that leaves the window open.
    var link: (String, () -> Void)?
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
                    .accessibilityLabel(title)
            }
            if !text.isEmpty {
                Text(text)
                    .font(.aitvaras(.body))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let detail, !detail.isEmpty {
                Text(detail)
                    .font(.aitvaras(.footnote, mono: true))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(AitvarasTokens.Space.sm)
                    .background(AitvarasTokens.Color.Surface.code, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
            }
            if let link {
                Button(link.0, action: link.1).buttonStyle(.aitvaras(.plain, size: .sm))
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

/// Says that the data is being updated, in the launch window. It shows only
/// if a migration runs and takes a while.
@MainActor
final class UpdateNotice {
    private var task: Task<Void, Never>?

    init(database: URL, in launch: LaunchWindow, after delay: Duration = .seconds(1)) {
        let path = database.path
        task = Task {
            async let waited: Void? = try? Task.sleep(for: delay)
            let needed = await Task.detached { databaseNeedsUpdate(dbPath: path) }.value
            await waited
            guard needed, !Task.isCancelled else { return }
            launch.show(.updating)
        }
    }

    /// Nothing shows after this.
    func cancel() {
        task?.cancel()
        task = nil
    }
}
