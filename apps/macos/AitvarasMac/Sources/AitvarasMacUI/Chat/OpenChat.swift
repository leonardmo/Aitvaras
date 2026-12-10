import AitvarasCore
import Foundation

/// The chat on screen: its transcript subscription and list. Closing it
/// stops the subscription; opening another chat makes a new one. A chat on
/// a paired device subscribes over the mesh with the same list.
@MainActor
public final class OpenChat {
    public let id: String
    /// The device that runs it.
    public let place: Place
    public let transcript: TranscriptListController
    let target: ChatTarget
    private var subscription: WindowScreenSubscription?

    init(id: String, place: Place, target: ChatTarget, actions: TranscriptActions) throws {
        self.id = id
        self.place = place
        self.target = target
        var requestWindow: (WindowRequest) -> Void = { _ in }
        transcript = TranscriptListController(request: { requestWindow($0) }, motion: .animated)
        transcript.actions = actions
        let subscription = try target.subscribeTranscript(
            chat: id,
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
