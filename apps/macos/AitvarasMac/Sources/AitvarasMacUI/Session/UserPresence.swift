import AitvarasCore
import AppKit

/// Tells the core whether the user is active in this window (D41), so their
/// other devices wait with their notifications. Only the fact goes there, no
/// key and no place.
@MainActor
final class UserPresence {
    /// More often says nothing new: the core counts a minute.
    static let every: TimeInterval = 5

    private let here: () -> Void
    private let left: () -> Void
    private var told: TimeInterval?
    private var monitor: Any?
    private var observers: [(NotificationCenter, NSObjectProtocol)] = []

    convenience init(core: AitvarasCore) {
        self.init(here: core.userIsHere, left: core.userLeft)
        monitor = NSEvent.addLocalMonitorForEvents(matching: [
            .keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown, .leftMouseDragged, .mouseMoved, .scrollWheel,
        ]) { [weak self] event in
            // A window behind another app's gets the wheel, too.
            MainActor.assumeIsolated { if NSApp?.isActive == true { self?.input(at: event.timestamp) } }
            return event
        }
        let workspace = NSWorkspace.shared.notificationCenter
        observe(.default, NSApplication.didBecomeActiveNotification) {
            $0.input(at: ProcessInfo.processInfo.systemUptime)
        }
        for (center, name) in [
            (.default, NSApplication.didResignActiveNotification),
            (workspace, NSWorkspace.screensDidSleepNotification), (workspace, NSWorkspace.willSleepNotification),
            (workspace, NSWorkspace.sessionDidResignActiveNotification),
            (DistributedNotificationCenter.default(), Notification.Name("com.apple.screenIsLocked")),
        ] as [(NotificationCenter, Notification.Name)] {
            observe(center, name) { $0.leave() }
        }
    }

    init(here: @escaping () -> Void, left: @escaping () -> Void) {
        self.here = here
        self.left = left
    }

    /// Something the user did, `time` seconds after the start of the Mac.
    func input(at time: TimeInterval) {
        if let told, time >= told, time - told < Self.every { return }
        told = time
        here()
    }

    /// A dictation goes on without a key or the pointer. It doesn't bring a
    /// user back who left or locked the Mac.
    func speaks(at time: TimeInterval) {
        if told != nil { input(at: time) }
    }

    func leave() {
        told = nil
        left()
    }

    func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        for (center, observer) in observers { center.removeObserver(observer) }
        observers = []
    }

    private func observe(
        _ center: NotificationCenter, _ name: Notification.Name, _ act: @escaping @MainActor (UserPresence) -> Void
    ) {
        observers.append((center, center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { if let self { act(self) } }
        }))
    }
}
