import AitvarasCore
import Foundation

/// Clearing old entries of the activity log of one place. That device asks
/// first, with a card of its own. The session keeps one per place, so a
/// question that comes while its page is closed waits for it.
@MainActor
@Observable
final class ActivityClearing {
    struct Question: Equatable {
        let card: String
        let summary: String
    }

    private(set) var question: Question?
    private(set) var busy = false
    /// How it went, until the next time; while there is a question, why the
    /// yes to it didn't arrive.
    private(set) var result: String?

    @ObservationIgnored private unowned let session: AppSession
    @ObservationIgnored private let place: Place

    init(session: AppSession, place: Place) {
        self.session = session
        self.place = place
    }

    func start(days: UInt32) async {
        guard !busy else { return }
        busy = true
        result = nil
        defer {
            busy = false
            question = nil
        }
        let asks = Asks { [weak self] card, summary in
            guard let self, self.busy else { return }
            self.question = Question(card: card, summary: summary)
        }
        do {
            // Nil when the user said no.
            guard let removed = try await session.clearActivity(days: days, on: place, listener: asks) else { return }
            switch removed {
            case 0: result = "No entries were old enough to clear."
            case 1: result = "Cleared 1 entry."
            default: result = "Cleared \(removed.formatted()) entries."
            }
        } catch {
            result = AppSession.describe(error)
        }
    }

    func answer(clear: Bool) async {
        guard let asked = question else { return }
        question = nil
        result = nil
        do {
            try await session.answerClearing(asked.card, on: place, approved: clear)
        } catch {
            // The card still waits there, and it is shown only once. After
            // a no nothing is cleared, so it may go.
            if busy, clear { question = asked }
            result = AppSession.describe(error)
        }
    }

    private final class Asks: ActivityClearListener {
        let present: @MainActor @Sendable (String, String) -> Void

        init(present: @escaping @MainActor @Sendable (String, String) -> Void) {
            self.present = present
        }

        func confirm(cardId: String, summary: String) {
            Task { @MainActor in present(cardId, summary) }
        }
    }
}
