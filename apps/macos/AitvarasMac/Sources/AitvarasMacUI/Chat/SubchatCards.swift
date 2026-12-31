import AitvarasCore
import AitvarasTokens
import SwiftUI

/// Whose card it is, where a card shows outside its own chat: a subchat's in
/// its parent, or any chat's over the open one (transcript-and-cards.md,
/// "Subchats" and "From any chat").
struct CardSource {
    let glyph: String
    let title: String
    /// Over another chat, where the panel says the name itself.
    var overChat = false
    var open: @MainActor () -> Void = {}
}

extension EnvironmentValues {
    /// Set around a subchat's card: every card's head names the subchat.
    @Entry var cardSource: CardSource?
    @Entry var cardTakesAnswer = CardGate()
    /// What the user entered, where it outlives the card's view.
    @Entry var cardInputs: CardInputs?
}

/// Asked right before a card sends an answer; it sends nothing on a no. Set
/// where a card can appear or change under the pointer.
struct CardGate {
    var takesAnswer: @MainActor () -> Bool = { true }

    @MainActor func callAsFunction() -> Bool { takesAnswer() }
}

extension CardSource {
    /// "Needs you, from the subchat Check the migration: Run a command?"
    static func label(waits: Bool, from source: CardSource?, _ title: String) -> String {
        guard waits else { return title }
        return source.map { "Needs you, from the \($0.overChat ? "chat" : "subchat") \($0.title): \(title)" } ?? "Needs you: \(title)"
    }
}

/// The glyph and name in the card's quiet line; the name opens the subchat.
struct CardSourceLink: View {
    let source: CardSource

    var body: some View {
        Button { source.open() } label: {
            HStack(spacing: AitvarasTokens.Space.xs) {
                GlyphIcon(name: source.glyph, state: .needsYou)
                Text(source.title)
                    .fontWeight(AitvarasTokens.FontWeight.medium)
                    .foregroundStyle(AitvarasTokens.Color.Text.link)
                    .lineLimit(1)
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .help("Open the subchat")
        .accessibilityLabel("From the subchat \(source.title). Opens it")
    }
}

/// One card of a subchat, as the parent shows it.
enum SubchatCard: Identifiable {
    /// An approval, a plan or questions of its own transcript.
    case row(PlacedSubchat, TranscriptRow)
    /// An approval of one of Aitvaras's own tools.
    case approval(PlacedSubchat, ApprovalCardView)
    case proposal(PlacedSubchat, ProposalView)

    var id: String {
        switch self {
        case .row(let subchat, let row): "\(subchat.id) row \(row.seq)"
        case .approval(let subchat, let card): "\(subchat.id) card \(card.id)"
        case .proposal(let subchat, let proposal): "\(subchat.id) proposal \(proposal.id) \(proposal.revision)"
        }
    }

    var subchat: PlacedSubchat {
        switch self {
        case .row(let subchat, _), .approval(let subchat, _), .proposal(let subchat, _): subchat
        }
    }

    /// Everything of `subchats` that waits for the user.
    @MainActor
    static func waiting(in subchats: [PlacedSubchat]) -> [SubchatCard] {
        subchats.flatMap { subchat in
            subchat.row.cards.filter { TranscriptLayouts.waits($0.item) }.map { .row(subchat, $0) }
                + subchat.row.approvals.map { .approval(subchat, $0) }
                + subchat.row.proposals.filter(\.waits).map { .proposal(subchat, $0) }
        }
    }
}

/// It is answered with the subchat's ID on the subchat's own device, so the
/// answer counts in both chats.
struct SubchatCardBox: View {
    let card: SubchatCard
    let session: AppSession
    let count: @MainActor () -> String?
    var overChat = false
    /// What the user entered, when it outlives this view.
    var kept: CardInputs?
    @State private var own = CardInputs()

    var body: some View {
        let inputs = kept ?? own
        let subchat = card.subchat
        let device = session.name(of: subchat.place)
        if let target = session.target(subchat.place) {
            Group {
                switch card {
                case .row(_, let row):
                    if let content = TranscriptLayouts.card(
                        row.item, actions: session.transcriptActions(target, chat: subchat.id), inputs: inputs, count: count)
                    {
                        AskCard(content: content, inputs: inputs)
                    }
                case .approval(_, let view):
                    ApprovalCardBox(
                        card: PlacedCard(
                            place: subchat.place, card: view,
                            deviceName: subchat.place == .mac ? nil : device),
                        session: session, count: count)
                case .proposal(_, let proposal):
                    if let connect = proposal.connects {
                        ConnectProposal(
                            proposal: proposal, connect: connect, target: target, settings: session.settings,
                            device: device, count: count)
                    } else {
                        ConfigurationProposalCard(
                            proposal: proposal, target: target, settings: session.settings, device: device, count: count)
                    }
                }
            }
            .environment(\.cardInputs, inputs)
            .environment(\.cardSource, CardSource(
                glyph: subchat.row.chat.glyph, title: subchat.row.chat.title, overChat: overChat
            ) {
                session.select(subchat.placed.selection)
            })
        }
    }
}
