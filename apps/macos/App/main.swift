import AitvarasMacUI
import AppKit

// The whole app lives in the AitvarasMac package; this is only the entry.
// The same program also watches the app, to open it again after a crash.
CrashWatch.runIfAsked()

MainActor.assumeIsolated {
    let app = NSApplication.shared
    let controller = AppController()
    app.delegate = controller
    app.setActivationPolicy(.regular)
    withExtendedLifetime(controller) {
        app.run()
    }
}
