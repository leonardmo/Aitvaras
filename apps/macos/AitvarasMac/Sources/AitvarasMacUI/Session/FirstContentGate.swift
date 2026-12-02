/// Waits until every screen has its first content, for at most a time
/// limit: a screen that is slow or keeps failing must never keep the window
/// from opening.
@MainActor
final class FirstContentGate<Screen: Hashable> {
    private let screens: Set<Screen>
    private var loaded: Set<Screen> = []
    private var waiting: [CheckedContinuation<Void, Never>] = []

    init(_ screens: Set<Screen>) {
        self.screens = screens
    }

    var isOpen: Bool { loaded == screens }

    func markLoaded(_ screen: Screen) {
        guard loaded.insert(screen).inserted, isOpen else { return }
        release()
    }

    /// Returns when every screen has loaded or `limit` has passed, whichever
    /// comes first. True if every screen loaded.
    @discardableResult
    func wait(within limit: Duration) async -> Bool {
        if isOpen { return true }
        let timeout = Task { [weak self] in
            do {
                try await Task.sleep(for: limit)
            } catch {
                return // the screens loaded first
            }
            self?.release()
        }
        await withCheckedContinuation { waiting.append($0) }
        timeout.cancel()
        return isOpen
    }

    private func release() {
        let continuations = waiting
        waiting = []
        for continuation in continuations { continuation.resume() }
    }
}
