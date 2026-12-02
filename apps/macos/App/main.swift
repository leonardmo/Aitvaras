import AitvarasMacUI
import AppKit

// The whole app lives in the AitvarasMac package; this is only the entry.
MainActor.assumeIsolated {
    let app = NSApplication.shared
    let controller = AppController()
    app.delegate = controller
    app.setActivationPolicy(.regular)
    withExtendedLifetime(controller) {
        app.run()
    }
}
