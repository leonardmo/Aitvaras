import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Waiting approval cards (transcript-and-cards.md, "Approval"). Until chats
/// exist they sit above the activity log, newest last.
struct ApprovalCardsView: View {
    let session: AppSession

    var body: some View {
        ScrollView {
            VStack(spacing: AitvarasTokens.Space.lg) {
                ForEach(session.allApprovals) { card in
                    ApprovalCardBox(card: card, session: session)
                }
            }
            .frame(maxWidth: Appearance.shared.chatSize * AitvarasTokens.ChatRatio.columnWidth)
            .padding(AitvarasTokens.Space.lg)
            .frame(maxWidth: .infinity)
        }
        .frame(maxHeight: 360)
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct ApprovalCardBox: View {
    let card: PlacedCard
    let session: AppSession
    @State private var inputs = CardInputs()

    var body: some View {
        let view = card.card
        AskCard(
            content: CardContent(
                request: RequestContent(
                    tool: view.title, title: view.title, summary: view.summary, detail: view.detail,
                    warnings: view.warnings).stopped(view.blocked, unreviewed: view.unreviewed),
                place: [view.projectName, card.deviceName.map { "on \($0)" }]
                    .compactMap(\.self).joined(separator: " "),
                buttons: buttons),
            inputs: inputs)
    }

    private var buttons: [RowButton] {
        let always = RowButton(title: card.card.conversation ? "Allow across project" : "Always allow in this project", kind: .plain) {
            session.approve(card, forProject: true)
        }
        return (card.card.canAllowForProject ? [always] : []) + [
            RowButton(title: "Deny", kind: .normal) { session.deny(card) },
            RowButton(title: card.card.conversation ? "Allow between chats" : "Allow once", kind: .primary) { session.approve(card, forProject: false) },
        ]
    }
}
