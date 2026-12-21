import AppKit
import Dispatch

/// Quits like ⌘Q when the process gets SIGTERM, instead of dying on the
/// spot: the session closes (settings written, agent CLIs ended) before the
/// app exits. `make install-mac` quits the installed app this way, since
/// asking it with an Apple event would need the Automation permission.
/// Info.plist's `AitvarasQuitsOnSIGTERM` tells it that this build does.
@MainActor
enum QuitSignal {
    private static var sources: [DispatchSourceSignal] = []

    /// `action` runs on the main thread for every `signal` the process gets.
    /// It runs from the run loop, as ⌘Q does, not inside the signal source's
    /// main-queue block: `terminate` waits in a nested run loop for the
    /// session to close, and that work is main-queue work too, which can't
    /// run while a main-queue block is still running.
    static func install(_ signal: Int32 = SIGTERM, action: @escaping @MainActor () -> Void = { NSApp.terminate(nil) }) {
        // Ignored by default, so only the source below sees it.
        Darwin.signal(signal, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: signal, queue: .main)
        source.setEventHandler {
            RunLoop.main.perform(inModes: [.default]) { MainActor.assumeIsolated { action() } }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
        source.resume()
        sources.append(source)
    }
}
