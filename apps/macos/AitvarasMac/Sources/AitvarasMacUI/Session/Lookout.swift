import AppKit
import Network

/// Looks for the user's other devices after this Mac woke up or changed
/// networks (#569), as the phone does: a connection that died meanwhile would
/// otherwise stay in use until the next check.
@MainActor
final class Lookout {
    /// Waking up brings several events within a moment; they make one look.
    static let gather: Duration = .seconds(1)

    private let wait: @Sendable () async -> Void
    private let look: () async -> Void
    private var looking: Task<Void, Never>?
    private var again = false
    private var knowsNetwork = false
    private let monitor = NWPathMonitor()
    private var wake: NSObjectProtocol?

    init(
        wait: @escaping @Sendable () async -> Void = { try? await Task.sleep(for: Lookout.gather) },
        look: @escaping () async -> Void
    ) {
        self.wait = wait
        self.look = look
    }

    /// Listens to the Mac. Tests call `woke` and `networkChanged` instead.
    func start() {
        wake = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.woke() }
        }
        monitor.pathUpdateHandler = { [weak self] path in
            let usable = path.status == .satisfied
            MainActor.assumeIsolated { self?.networkChanged(usable: usable) }
        }
        monitor.start(queue: .main)
    }

    func stop() {
        if let wake { NSWorkspace.shared.notificationCenter.removeObserver(wake) }
        wake = nil
        monitor.cancel()
        looking?.cancel()
        looking = nil
        again = false
    }

    func woke() { lookSoon() }

    /// The first one only says how things are. Without a network there is
    /// nobody to find.
    func networkChanged(usable: Bool) {
        defer { knowsNetwork = true }
        if knowsNetwork, usable { lookSoon() }
    }

    private func lookSoon() {
        // One that is under way may have missed this.
        again = true
        guard looking == nil else { return }
        looking = Task { [weak self, wait] in
            while !Task.isCancelled, self?.again == true {
                await wait()
                guard !Task.isCancelled, let self else { return }
                again = false
                await look()
            }
            if !Task.isCancelled { self?.looking = nil }
        }
    }
}
