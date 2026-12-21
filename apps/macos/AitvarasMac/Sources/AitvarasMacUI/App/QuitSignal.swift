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
        // Caught by a handler that does nothing, so only the source below
        // acts on it. Not ignored: an ignored signal stays ignored in every
        // program the app starts (agent CLIs and their commands), a caught
        // one goes back to its default when a program starts.
        var handler = sigaction()
        handler.__sigaction_u.__sa_handler = { _ in }
        handler.sa_flags = SA_RESTART
        sigemptyset(&handler.sa_mask)
        sigaction(signal, &handler, nil)
        let source = DispatchSource.makeSignalSource(signal: signal, queue: .main)
        source.setEventHandler {
            RunLoop.main.perform(inModes: [.default]) { MainActor.assumeIsolated { action() } }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
        source.resume()
        sources.append(source)
    }
}
