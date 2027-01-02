import Foundation

/// The system's notifications, heard on the main thread until this goes away.
/// One that is sent there is heard before `post` returns, one from another
/// thread when the main one gets to it. A `selector:` bound to the main actor
/// would end the app on any other thread (`scripts/check-crash-patterns.py`).
final class MainSignals {
    private var heard: [any NSObjectProtocol] = []

    func hear(_ name: Notification.Name, from sender: AnyObject? = nil, _ act: @escaping @MainActor () -> Void) {
        heard.append(NotificationCenter.default.addObserver(forName: name, object: sender, queue: .main) { _ in
            MainActor.assumeIsolated(act)
        })
    }

    deinit {
        for one in heard { NotificationCenter.default.removeObserver(one) }
    }
}
