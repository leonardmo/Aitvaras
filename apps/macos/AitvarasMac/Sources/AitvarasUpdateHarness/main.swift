// Drives `AppUpdater` against an app bundle and a feed, for the update
// tests (scripts/test-mac-update.sh). Not shipped.
//
//   aitvaras-update-harness <app bundle> <feed URL> [check|install]
//
// `install` approves whatever version the feed offers, as the user would
// after the card. Prints the final state and exits 0 when an update was
// installed, 1 when nothing was offered and 2 on an error.

import AitvarasUpdates
import AppKit

let arguments = CommandLine.arguments
guard arguments.count >= 3, let bundle = Bundle(path: arguments[1]) else {
    FileHandle.standardError.write(Data("usage: aitvaras-update-harness <app> <feed> [check|install]\n".utf8))
    exit(64)
}
let install = arguments.count < 4 || arguments[3] == "install"
nonisolated(unsafe) var kept: AnyObject?

MainActor.assumeIsolated {
    let updater = AppUpdater(bundle: bundle, pinned: false, feedOverride: arguments[2])
    updater.onChange = { state in
        print("state: \(state)")
        switch state {
        case .available(let version) where install:
            updater.install(approved: version)
        case .available, .upToDate:
            exit(1)
        case .unsupported, .failed:
            exit(2)
        default:
            break
        }
    }
    updater.onCycleEnd = { installed, error in
        if let error { print("error: \(error)") }
        // Sparkle's installer runs on in its own process; it finishes once
        // this one, the updater's host, has exited.
        exit(installed ? 0 : (error == nil ? 1 : 2))
    }
    if case .unsupported(let reason) = updater.state {
        print("unsupported: \(reason)")
        exit(2)
    }
    kept = updater
    updater.check()
}
RunLoop.main.run()
