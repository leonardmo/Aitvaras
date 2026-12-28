import AitvarasCore
import SwiftUI

/// The CLI a chat runs on is outdated (transcript-and-cards.md, "An outdated
/// agent"). The words are the core's.
struct OutdatedAgentCard: View {
    let card: OutdatedAgent
    /// Opens the device's page, or only puts the card away.
    let answer: @MainActor (_ opens: Bool) -> Void

    var body: some View { AskCard(content: content, inputs: CardInputs()) }

    var content: CardContent {
        var buttons = [RowButton(title: "Open Settings", kind: .primary) { answer(true) }]
        if !card.stays { buttons.insert(RowButton(title: "Not now", kind: .normal) { answer(false) }, at: 0) }
        return CardContent(
            symbol: "arrow.down.circle", title: card.title, subtitle: card.detail, tone: .quiet,
            body: .request(RequestContent(tool: "", summary: "", detail: "", warnings: [])), buttons: buttons)
    }
}
