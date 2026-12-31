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
    /// Its place among a chat's waiting cards.
    var count: (@MainActor () -> String?)?
    @State private var inputs = CardInputs()

    var body: some View {
        let view = card.card
        let request = RequestContent(
            tool: view.title, title: view.title, summary: view.summary, detail: view.detail,
            warnings: view.warnings, hosts: view.hosts, command: view.command).stopped(view.blocked, unreviewed: view.unreviewed)
            .allowing(view.alwaysCommand).forChat(view.forChat).publishing(view.publish, title: view.title)
            .onServer(view.server, title: view.title)
        var content = CardContent(
            request: request, place: Self.place(project: view.projectName, device: card.deviceName),
            buttons: buttons(always: request.always), count: count)
        // The core doesn't explain commands on a server.
        content.explain = request.command == nil || view.server != nil ? nil : session.explanation(of: card)
        return AskCard(content: content, inputs: inputs)
    }

    /// What follows "On": the project, the device, or one on the other.
    static func place(project: String?, device: String?) -> String? {
        guard let project, let device else { return project ?? device }
        return "\(project) on \(device)"
    }

    private func buttons(always title: String) -> [RowButton] {
        if card.card.server?.chooses == true {
            return Self.serverAnswers(
                deny: { session.deny(card) }, look: { session.approve(card, forProject: false) },
                change: { session.approveChanges(card) })
        }
        let always = RowButton(title: card.card.conversation ? "Allow across project" : title, kind: .plain) {
            session.approve(card, forProject: true)
        }
        return (card.card.canAllowForProject ? [always] : []) + [
            RowButton(title: "Deny", kind: .normal) { session.deny(card) },
            RowButton(title: Self.allow(card.card), kind: .primary) { session.approve(card, forProject: false) },
        ]
    }

    /// A server has two kinds of yes.
    static func serverAnswers(
        deny: @escaping @MainActor () -> Void, look: @escaping @MainActor () -> Void,
        change: @escaping @MainActor () -> Void
    ) -> [RowButton] {
        [
            RowButton(title: "Don't allow", kind: .normal, action: deny),
            RowButton(title: "Only look", kind: .normal, action: look),
            RowButton(title: "Look and change", kind: .primary, action: change),
        ]
    }

    /// Never "once" where the answer holds for longer.
    static func allow(_ card: ApprovalCardView) -> String {
        card.forChat ? "Allow in this chat" : card.conversation ? "Allow between chats" : "Allow once"
    }
}
