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
    /// Opens the app again if it crashes.
    private var watcher: Process?
    #if DEBUG
    private let gallery = GalleryWindow()
    #endif
    /// Shown anyway after this long, so a slow disk never hides the app.
    private static let firstContentLimit: Duration = .seconds(3)

    /// Told to quit by a signal: without the question.
    private var quitting = false

    override public init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = MainMenu.build(settingsTarget: self)
        QuitSignal.install { [weak self] in
            // Nobody may be there to answer.
            self?.quitting = true
            NSApp.terminate(nil)
        }
        Appearance.shared.apply()
        #if DEBUG
        if GalleryWindow.only {
            gallery.show()
            return
        }
        #endif
        let notifier = MacNotifier.fromEnvironment()
        notifier.requestPermission()
        Task { await start(notifier) }
    }

    /// Opens the session, however many tries it takes. Only the user ends
    /// the app when that fails (launch-and-notices.md, "Problems").
    private func start(_ notifier: MacNotifier) async {
        // Off the main thread, like all file system and process work here.
        watcher = await Task.detached(priority: .userInitiated) { CrashWatch.start() }.value
        let launch = LaunchWindow()
        let opened = await launch.open {
            let directory = try await Task.detached(priority: .userInitiated) {
                try StateDirectory.resolve()
            }.value
            let database = directory.appendingPathComponent("core.sqlite")
            let notice = UpdateNotice(database: database, in: launch)
            defer { notice.cancel() }
            let session = try await AppSession.open(
                database: database, notifier: notifier, userCheck: SystemUserCheck.forApp())
            self.session = session
            // Screens that load later fill in when they arrive.
            await session.firstContent(within: Self.firstContentLimit)
            return (session, directory)
        }
        guard let (session, directory) = opened else { return NSApp.terminate(nil) }
        showWindow(session)
        notifier.open = { [weak self, weak session] target in
            NSApp.activate()
            self?.window?.makeKeyAndOrderFront(nil)
            session?.open(notice: target)
        }
        notifier.openFile = { [weak self, weak session] file in
            NSApp.activate()
            self?.window?.makeKeyAndOrderFront(nil)
            session?.open(file: file)
        }
        launch.close()
        await sayIfItCrashed(session, directory: directory)
        await connectDevices(session, directory: directory)
    }

    /// After a crash, the error bar says so once. An error that is already
    /// there matters more; the next start says it then.
    private func sayIfItCrashed(_ session: AppSession, directory: URL) async {
        guard session.lastError == nil else { return }
        let crashed = await Task.detached { CrashRecord.take(in: directory) }.value
        if crashed { session.lastError = CrashRecord.message }
    }

    /// Reaches paired devices with this Mac's key from the
    /// Keychain, one key per state directory. Isolated profiles
    /// (`AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1`) keep it in memory, so a
    /// test run never writes to the Keychain.
    private func connectDevices(_ session: AppSession, directory: URL) async {
        let keys: DeviceKeyStore = AppSession.agentsAllowed
            ? KeychainKeyStore(account: directory.path, backend: SystemKeychain())
            : MemoryKeyStore()
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "dev"
        await session.connectDevices(
            keys: keys,
            peersFile: directory.appendingPathComponent("peers.json"),
            name: Host.current().localizedName ?? "Mac",
            version: version)
    }

    public func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        #if DEBUG
        if GalleryWindow.only { return true }
        #endif
        // Not for the launch window: the main one follows it.
        return window != nil
    }

    public func applicationShouldHandleReopen(
        _ sender: NSApplication, hasVisibleWindows: Bool
    ) -> Bool {
        window?.makeKeyAndOrderFront(nil)
        return true
    }

    public func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if !quitting, let question = session?.commands.quitQuestion, !confirmQuit(question) { return .terminateCancel }
        // The user is done: a crash from here on opens nothing.
        watcher?.terminate()
        guard let session else { return .terminateNow }
        Task {
            await session.close()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    private func confirmQuit(_ question: String) -> Bool {
        let alert = NSAlert()
        alert.messageText = question
        alert.addButton(withTitle: "Quit")
        alert.addButton(withTitle: "Cancel")
        return alert.runModal() == .alertFirstButtonReturn
    }

    /// From the message field to the terminal beside the chat, and back.
    @objc func switchToTerminal(_ sender: Any?) {
        if let window { TerminalScrollView.switchFocus(in: window) }
    }

    @objc func findInChat(_ sender: Any?) {
        guard let session, let chat = session.openChat else { return }
        session.find.open(chat)
        window?.makeKeyAndOrderFront(nil)
    }

    @objc func searchChats(_ sender: Any?) {
        session?.search.presented = true
        window?.makeKeyAndOrderFront(nil)
    }

    @objc func showSettings(_ sender: Any?) {
        session?.select(.settings)
        window?.makeKeyAndOrderFront(nil)
    }

    #if DEBUG
    @objc func showGallery(_ sender: Any?) { gallery.show() }
    #endif

    @objc func switchAppearance(_ sender: Any?) {
        Appearance.shared.switchMode(
            from: NSApp.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua)
    }

    @objc func makeTextBigger(_ sender: Any?) { Appearance.shared.makeChatTextBigger() }
    @objc func makeTextSmaller(_ sender: Any?) { Appearance.shared.makeChatTextSmaller() }
    @objc func makeTextActualSize(_ sender: Any?) { Appearance.shared.resetChatTextSize() }

    @objc func toggleSidebar(_ sender: Any?) {
        let width = window?.contentView?.bounds.width ?? NSWindow.defaultSize.width
        Appearance.shared.toggleSidebar(windowWidth: width)
    }

    private func showWindow(_ session: AppSession) {
        let window = NSWindow.shell(title: "Aitvaras", content: RootView(session: session))
        window.setFrameAutosaveName("AitvarasMain")
        self.window = window
        window.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }
}

/// Where this app keeps its data. `AITVARAS_STATE_DIR` moves it (isolated
/// profiles).
enum StateDirectory {
    static func resolve() throws -> URL {
        let directory: URL
        if let custom = ProcessInfo.processInfo.environment["AITVARAS_STATE_DIR"], !custom.isEmpty {
            directory = URL(fileURLWithPath: custom, isDirectory: true)
        } else {
            directory = try FileManager.default
                .url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
                .appendingPathComponent("Aitvaras", isDirectory: true)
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
        edit.addItem(.separator())
        edit.addItem(withTitle: "Find in Chat…", action: #selector(AppController.findInChat(_:)),
                     keyEquivalent: "f").target = settingsTarget
        let search = edit.addItem(withTitle: "Search All Chats…", action: #selector(AppController.searchChats(_:)),
                                  keyEquivalent: "f")
        search.keyEquivalentModifierMask = [.command, .shift]
        search.target = settingsTarget
        menu.addItem(submenu(edit, title: "Edit"))

        let view = NSMenu(title: "View")
        let sidebar = view.addItem(
            withTitle: "Show or Hide Sidebar", action: #selector(AppController.toggleSidebar(_:)), keyEquivalent: "s")
        sidebar.keyEquivalentModifierMask = [.command, .control]
        sidebar.target = settingsTarget
        let terminal = view.addItem(
            withTitle: "Switch to the Terminal or Back", action: #selector(AppController.switchToTerminal(_:)),
            keyEquivalent: "t")
        terminal.keyEquivalentModifierMask = [.command, .control]
        terminal.target = settingsTarget
        let appearance = view.addItem(
            withTitle: "Switch Appearance", action: #selector(AppController.switchAppearance(_:)), keyEquivalent: "l")
        appearance.keyEquivalentModifierMask = [.command, .shift]
        appearance.target = settingsTarget
        view.addItem(.separator())
        // The chat text size (transcript-and-cards.md). ⌘= is the key
        // under +; ⇧⌘= types + itself on most layouts.
        for (title, action, key) in [
            ("Actual Size", #selector(AppController.makeTextActualSize(_:)), "0"),
            ("Make Text Bigger", #selector(AppController.makeTextBigger(_:)), "+"),
            ("Make Text Smaller", #selector(AppController.makeTextSmaller(_:)), "-"),
        ] {
            view.addItem(withTitle: title, action: action, keyEquivalent: key).target = settingsTarget
        }
        menu.addItem(submenu(view, title: "View"))

        let window = NSMenu(title: "Window")
        window.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        window.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
        #if DEBUG
        window.addItem(.separator())
        let gallery = window.addItem(
            withTitle: "Component Gallery", action: #selector(AppController.showGallery(_:)), keyEquivalent: "")
        gallery.target = settingsTarget
        #endif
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

extension AppController: NSMenuItemValidation {
    /// The text size items grey out at the ends of the range, and Actual
    /// Size when the text is at it.
    public func validateMenuItem(_ item: NSMenuItem) -> Bool {
        let size = Appearance.shared.chatSize
        switch item.action {
        case #selector(makeTextBigger(_:)): return size < AitvarasTokens.Chat.sizeMax
        case #selector(makeTextSmaller(_:)): return size > AitvarasTokens.Chat.sizeMin
        case #selector(makeTextActualSize(_:)): return size != AitvarasTokens.Chat.size
        default: return true
        }
    }
}
