import AitvarasCore
import Foundation

/// Keeps macOS from napping the app while this Mac is needed: a chat or a
/// command runs here, someone signs an agent in, or another device has one of
/// its chats open (#585). The core runs in this process, so a nap slows it
/// too. It never keeps the Mac awake: that is `KeepAwake`, which the user
/// switches on.
///
/// The core calls it on its own threads, so a busy main thread delays nothing.
final class NoNap: WorkListener, @unchecked Sendable {
    /// User-initiated work isn't napped; this one lets the Mac sleep.
    static let options: ProcessInfo.ActivityOptions = .userInitiatedAllowingIdleSystemSleep

    private let begin: () -> NSObjectProtocol
    private let end: (NSObjectProtocol) -> Void
    private let lock = NSLock()
    /// Both only under `lock`.
    private var activity: NSObjectProtocol?
    private var isClosed = false

    init(
        begin: @escaping () -> NSObjectProtocol = {
            ProcessInfo.processInfo.beginActivity(options: NoNap.options, reason: "Chats run or are open on another device")
        },
        end: @escaping (NSObjectProtocol) -> Void = ProcessInfo.processInfo.endActivity
    ) {
        self.begin = begin
        self.end = end
    }

    deinit { close() }

    var isHeld: Bool { lock.withLock { activity != nil } }

    func onWork(needed: Bool) {
        lock.withLock {
            if needed, !isClosed, activity == nil {
                activity = begin()
            } else if !needed, let held = activity {
                activity = nil
                end(held)
            }
        }
    }

    /// Ends it for good, whatever the core still says.
    func close() {
        lock.withLock { isClosed = true }
        onWork(needed: false)
    }
}
