import AitvarasCore
import Foundation

/// The chat on screen: its transcript subscription and list. Closing it
/// stops the subscription; opening another chat makes a new one.
@MainActor
public final class OpenChat {
    public let id: String
    public let transcript: TranscriptListController
    private var subscription: WindowScreenSubscription?

    init(id: String, core: AitvarasCore, actions: TranscriptActions) throws {
        self.id = id
        var requestWindow: (WindowRequest) -> Void = { _ in }
        transcript = TranscriptListController { requestWindow($0) }
        transcript.actions = actions
        let subscription = try core.subscribeTranscript(
            chatId: id,
            window: .tail(rows: TranscriptListController.tailRows),
            listener: PatchFeed<TranscriptPatch> { [weak transcript] in transcript?.apply($0) })
        self.subscription = subscription
        requestWindow = { [weak subscription] in subscription?.setWindow(window: $0) }
    }

    /// No listener call follows once this returns.
    func close() async {
        await subscription?.close()
        subscription = nil
    }
}
