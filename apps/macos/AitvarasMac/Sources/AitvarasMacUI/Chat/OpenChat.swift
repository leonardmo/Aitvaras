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
    /// A read-only copy of another device's chat, kept on this Mac.
    public let isMirror: Bool
    private var subscription: WindowScreenSubscription?

    init(id: String, place: Place, target: ChatTarget, actions: TranscriptActions, panels: PanelMemory, mirror: Bool = false) throws {
        self.id = id
        self.place = place
        self.target = target
        isMirror = mirror
        var requestWindow: (WindowRequest) -> Void = { _ in }
        transcript = TranscriptListController(request: { requestWindow($0) }, motion: .animated, panels: panels)
        transcript.actions = actions
        let feed = PatchFeed<TranscriptPatch> { [weak transcript] in transcript?.apply($0) }
        let window = WindowRequest.tail(rows: TranscriptListController.tailRows)
        let subscription = if mirror, case .mac(let core) = target {
            try core.subscribeMirrorTranscript(chatId: id, window: window, listener: feed)
        } else {
            try target.subscribeTranscript(chat: id, window: window, listener: feed)
        }
        self.subscription = subscription
        requestWindow = { [weak subscription] in subscription?.setWindow(window: $0) }
    }

    /// No listener call follows once this returns.
    func close() async {
        await subscription?.close()
        subscription = nil
    }
}
