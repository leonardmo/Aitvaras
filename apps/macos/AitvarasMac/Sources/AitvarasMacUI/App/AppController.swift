import AitvarasTokens
import AppKit
import SwiftUI

/// The app's lifecycle. The window appears only once every screen has its
/// first content, so it never opens empty or with a spinner.
@MainActor
public final class AppController: NSObject, NSApplicationDelegate {
    private var session: AppSession?
    private var window: NSWindow?
    /// Shown anyway after this long, so a slow disk never hides the app.
    private static let firstContentLimit: Duration = .seconds(3)

    override public init() {
        super.init()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = MainMenu.build()
        let notifier = MacNotifier.fromEnvironment()
        notifier.requestPermission()
        Task {
            do {
                let database = try StateDirectory.resolve().appendingPathComponent("core.sqlite")
                let session = try await AppSession.open(database: database, notifier: notifier)
                self.session = session
                await withTaskGroup(of: Void.self) { group in
                    group.addTask { await session.firstContent() }
                    group.addTask { try? await Task.sleep(for: Self.firstContentLimit) }
                    await group.next()
                    group.cancelAll()
                }
                showWindow(session)
            } catch {
                fail(error)
            }
        }
    }

    public func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    public func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let session else { return .terminateNow }
        Task {
            await session.close()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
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
        let alert = NSAlert()
        alert.messageText = "Aitvaras couldn't start"
        alert.informativeText = AppSession.describe(error)
        alert.addButton(withTitle: "Quit")
        alert.runModal()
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
    static func build() -> NSMenu {
        let menu = NSMenu()

        let app = NSMenu()
        app.addItem(withTitle: "About Aitvaras", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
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
