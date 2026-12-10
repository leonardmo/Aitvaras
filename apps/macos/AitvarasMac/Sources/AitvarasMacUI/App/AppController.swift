import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// The app's lifecycle. The window appears only once every screen has its
/// first content, so it never opens empty or with a spinner.
@MainActor
public final class AppController: NSObject, NSApplicationDelegate {
    private var session: AppSession?
    private var window: NSWindow?
    private var settingsWindow: NSWindow?
    /// Shown anyway after this long, so a slow disk never hides the app.
    private static let firstContentLimit: Duration = .seconds(3)

    override public init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = MainMenu.build(settingsTarget: self)
        let notifier = MacNotifier.fromEnvironment()
        notifier.requestPermission()
        Task {
            do {
                // File system work stays off the main thread.
                let directory = try await Task.detached(priority: .userInitiated) {
                    try StateDirectory.resolve()
                }.value
                let database = directory.appendingPathComponent("core.sqlite")
                let notice = UpdateNotice(database: database)
                defer { notice.close() }
                let session = try await AppSession.open(database: database, notifier: notifier)
                self.session = session
                // Screens that load later fill in when they arrive.
                await session.firstContent(within: Self.firstContentLimit)
                showWindow(session)
                notice.close()
                await connectDevices(session, directory: directory)
            } catch {
                fail(error)
            }
        }
    }

    /// Reaches paired devices (outgoing only) with this Mac's key from the
    /// Keychain, one key per state directory. Isolated profiles
    /// (`AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1`) keep it in memory, so a
    /// test run never writes to the Keychain.
    private func connectDevices(_ session: AppSession, directory: URL) async {
        let keys: DeviceKeyStore = AppSession.agentsAllowed
            ? KeychainKeyStore(account: directory.path)
            : MemoryKeyStore()
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "dev"
        await session.connectDevices(
            keys: keys,
            peersFile: directory.appendingPathComponent("peers.json"),
            name: Host.current().localizedName ?? "Mac",
            version: version)
    }

    public func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        // Not for the update notice: an alert may follow it.
        window != nil
    }

    public func applicationShouldHandleReopen(
        _ sender: NSApplication, hasVisibleWindows: Bool
    ) -> Bool {
        window?.makeKeyAndOrderFront(nil)
        return true
    }

    public func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let session else { return .terminateNow }
        Task {
            await session.close()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    @objc func showSettings(_ sender: Any?) {
        guard let session else { return }
        if let settingsWindow {
            settingsWindow.makeKeyAndOrderFront(nil)
            return
        }
        let host = NSHostingController(rootView: ActivitySettingsView(session: session))
        let settingsWindow = NSWindow(contentViewController: host)
        settingsWindow.styleMask = [.titled, .closable]
        settingsWindow.title = "Settings"
        settingsWindow.isReleasedWhenClosed = false
        settingsWindow.center()
        self.settingsWindow = settingsWindow
        settingsWindow.makeKeyAndOrderFront(nil)
    }

    private func showWindow(_ session: AppSession) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.title = "Aitvaras"
        window.contentMinSize = NSSize(
            width: AitvarasTokens.Layout.windowMinWidth,
            height: AitvarasTokens.Layout.windowMinHeight)
        let host = NSHostingController(rootView: RootView(session: session))
        // The window decides its size; SwiftUI never resizes it.
        host.sizingOptions = []
        window.contentViewController = host
        window.setContentSize(NSSize(width: 1100, height: 720))
        window.center()
        window.setFrameAutosaveName("AitvarasMain")
        window.isReleasedWhenClosed = false
        self.window = window
        window.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }

    private func fail(_ error: Error) {
        LaunchProblem(error).show()
        NSApp.terminate(nil)
    }
}

/// Where this app keeps its data: separate from the frozen app's, so both
/// run side by side. `AITVARAS_STATE_DIR` moves it (isolated profiles).
enum StateDirectory {
    static func resolve() throws -> URL {
        let directory: URL
        if let custom = ProcessInfo.processInfo.environment["AITVARAS_STATE_DIR"], !custom.isEmpty {
            directory = URL(fileURLWithPath: custom, isDirectory: true)
        } else {
            directory = try FileManager.default
                .url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
                .appendingPathComponent("Aitvaras Next", isDirectory: true)
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }
}

/// A plain menu bar: the standard App, Edit and Window menus.
@MainActor
enum MainMenu {
    static func build(settingsTarget: AppController) -> NSMenu {
        let menu = NSMenu()

        let app = NSMenu()
        app.addItem(withTitle: "About Aitvaras", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        app.addItem(.separator())
        let settings = app.addItem(
            withTitle: "Settings…", action: #selector(AppController.showSettings(_:)), keyEquivalent: ",")
        settings.target = settingsTarget
        app.addItem(.separator())
        app.addItem(withTitle: "Hide Aitvaras", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        let others = app.addItem(withTitle: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
        others.keyEquivalentModifierMask = [.command, .option]
        app.addItem(.separator())
        app.addItem(withTitle: "Quit Aitvaras", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        menu.addItem(submenu(app, title: "Aitvaras"))

        let edit = NSMenu(title: "Edit")
        edit.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        edit.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        edit.addItem(.separator())
        edit.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        menu.addItem(submenu(edit, title: "Edit"))

        let window = NSMenu(title: "Window")
        window.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        window.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
        menu.addItem(submenu(window, title: "Window"))
        NSApp.windowsMenu = window
        return menu
    }

    private static func submenu(_ menu: NSMenu, title: String) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        item.submenu = menu
        return item
    }
}
