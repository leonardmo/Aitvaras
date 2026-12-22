// Drives `AppUpdater` against an app bundle and a feed, for the update
// tests (scripts/test-mac-update.sh). Not shipped.
//
//   aitvaras-update-harness <app bundle> <feed URL> [check|install [version]|background|quit|quit-off|quit-off-early|quit-check]
//
// `install` approves whatever version the feed offers, as the user would
// after the card; `install <version>` approves that version instead, as if
// the card had shown it and the feed changed since. `background` starts a
// scheduled check and approves the offer it shows while that check still
// runs. `quit` is "Update on its own": the offer is downloaded and checked, and
// installs once this process, its host, ends; `quit-off` turns the setting off
// before that, `quit-off-early` while it still downloads, and `quit-check`
// runs a scheduled check before it. Prints the final state and exits 0 when an update was installed,
// 1 when nothing was installed and 2 on an error.

import AitvarasUpdates
import AppKit

// A run the test script had to stop still shows how far it got.
setvbuf(stdout, nil, _IOLBF, 0)

let arguments = CommandLine.arguments
guard arguments.count >= 3, let bundle = Bundle(path: arguments[1]) else {
    FileHandle.standardError.write(Data("usage: aitvaras-update-harness <app> <feed> [check|install [version]|background|quit|quit-off|quit-off-early|quit-check]\n".utf8))
    exit(64)
}
let mode = arguments.count < 4 ? "install" : arguments[3]
let install = mode != "check"
let approved = arguments.count > 4 ? arguments[4] : nil
var approvedOnce = false
var checkedAgain = false
nonisolated(unsafe) var kept: AnyObject?

MainActor.assumeIsolated {
    let updater = AppUpdater(bundle: bundle, pinned: false, feedOverride: arguments[2])
    updater.onChange = { state in
        print("state: \(state)")
        switch state {
        case .available(let version) where install && !approvedOnce:
            approvedOnce = true
            updater.install(approved: approved ?? version, atQuit: mode.hasPrefix("quit"))
        case .downloading where mode == "quit-off-early":
            // From outside the call that set the state, as the setting is.
            DispatchQueue.main.async { updater.setAutomatic(false) }
        case .idle where mode == "quit-off-early" && approvedOnce:
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { exit(1) }
        case .ready where mode == "quit-check" && !checkedAgain:
            checkedAgain = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { updater.checkInBackground() }
            // The state doesn't change when it keeps waiting.
            DispatchQueue.main.asyncAfter(deadline: .now() + 6) { exit(0) }
        case .ready where mode != "quit-off":
            // For `quit-off-early` this is the failure: it would install.
            exit(0)
        case .available where mode == "quit-check" && approvedOnce:
            print("the staged update was thrown away")
            exit(1)
        case .ready:
            updater.setAutomatic(false)
        case .available where mode.hasPrefix("quit-off") && approvedOnce:
            // Sparkle cancels the staged update once this callback returns.
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { exit(1) }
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
        if mode.hasPrefix("quit"), error == nil { return }
        // Sparkle's installer runs on in its own process; it finishes once
        // this one, the updater's host, has exited.
        exit(installed ? 0 : (error == nil ? 1 : 2))
    }
    if case .unsupported(let reason) = updater.state {
        print("unsupported: \(reason)")
        exit(2)
    }
    kept = updater
    if mode == "background" { updater.checkInBackground() } else { updater.check() }
}
RunLoop.main.run()
