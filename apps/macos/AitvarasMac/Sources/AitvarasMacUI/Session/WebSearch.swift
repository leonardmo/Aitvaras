import AitvarasCore

extension AppSession {
    /// The search service of `place`; `nil` while it isn't known.
    func webSearch(on place: Place) -> WebSearchView? {
        switch place {
        case .mac: macWebSearch
        case .device(let id): device(id)?.details?.webSearch
        }
    }

    func startWebSearch() {
        guard webSearchSubscription == nil else { return }
        webSearchSubscription = core.subscribeWebSearch(listener: WebSearchFeed { [weak self] in
            self?.macWebSearch = $0
        })
    }

    /// Tries a service there and keeps it. Returns what is wrong, for the
    /// sheet.
    func setWebSearch(_ input: WebSearchInput, on place: Place) async -> String? {
        guard let target = target(place) else { return "\(name(of: place)) isn't connected." }
        do {
            switch target {
            case .mac(let c): try await c.setWebSearch(input: input)
            case .device(let r): try await r.setWebSearch(input: input)
            }
            return nil
        } catch {
            return Self.describe(error)
        }
    }

    func removeWebSearch(on place: Place) {
        guard let target = target(place) else { return }
        run(target) {
            switch $0 {
            case .mac(let c): try await c.removeWebSearch()
            case .device(let r): try await r.removeWebSearch()
            }
        }
    }
}

/// Hands the core's view to the main actor, in order.
final class WebSearchFeed: WebSearchListener {
    private let stream: AsyncStream<WebSearchView>.Continuation

    init(_ apply: @escaping @MainActor (WebSearchView) -> Void) {
        let (values, stream) = AsyncStream<WebSearchView>.makeStream(bufferingPolicy: .bufferingNewest(1))
        self.stream = stream
        Task { @MainActor in
            for await view in values { apply(view) }
        }
    }

    deinit { stream.finish() }

    func onWebSearch(view: WebSearchView) { stream.yield(view) }
}
