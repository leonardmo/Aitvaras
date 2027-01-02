import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The cards of one chat that wait for the user, in the order they show:
/// those in the transcript, then those below it.
@MainActor
@Observable
final class WaitingCards {
    enum Card: Equatable {
        /// A transcript row, by `seq`.
        case row(UInt64)
        /// One below the transcript, from 0.
        case below(Int)
    }

    private var rows: [UInt64] = []
    private var footer = 0

    var total: Int { rows.count + footer }

    /// "1 of 3"; nothing when it's the only one.
    func count(of card: Card) -> String? {
        guard total > 1 else { return nil }
        let place: Int? = switch card {
        case .row(let seq): rows.firstIndex(of: seq)
        case .below(let index): index < footer ? rows.count + index : nil
        }
        return place.map { "\($0 + 1) of \(total)" }
    }

    func contains(_ seq: UInt64) -> Bool { rows.contains(seq) }

    /// Returns whether anything changed.
    func update(rows next: [UInt64]) -> Bool {
        guard rows != next else { return false }
        rows = next
        return true
    }

    func update(footer next: Int) -> Bool {
        guard footer != next else { return false }
        footer = next
        return true
    }
}

struct WaitingCount: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.footnote))
            .monospacedDigit()
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .fixedSize()
    }
}

/// The cards below the transcript that wait for the user: subchats to
/// start, configuration proposals (settings-and-proposals.md), servers that
/// lack a sign-in on this Mac, the offer of a project's own list, and what the
/// policy asks about this chat's Aitvaras tools, which waited unseen when
/// only the Activity page had them (S1).
struct ChatCards: View {
    let session: AppSession
    let chat: OpenChat
    let subchats: [WorkerCard]
    let proposals: [ProposalView]
    let signIns: [McpServerRow]
    let approvals: [PlacedCard]
    /// Servers the project's own list offers, and what answers that.
    let offered: [String]
    let answerOffer: @MainActor (_ review: Bool) async throws -> Void
    /// What waits in its subchats, below its own cards.
    var fromSubchats: [SubchatCard] = []
    /// Its CLI is outdated: nothing waits for that, so it doesn't count.
    var outdated: OutdatedAgent?
    var answerOutdated: @MainActor (OutdatedAgent, _ opens: Bool) -> Void = { _, _ in }
    /// Right below the answer. Like the review, they wait for nobody.
    var suggestions: [String] = []
    var review: ReviewView?
    var answerReview: @MainActor (ReviewWords.Action) async -> Void = { _ in }

    /// A subchat that started or failed only tells so.
    private var drafts: [String] { subchats.filter { $0.state == .draft }.map(\.id) }

    private var waitingProposals: [String] { proposals.filter(\.waits).map(\.id) }

    private var own: Int {
        drafts.count + waitingProposals.count + signIns.count + approvals.count + (offered.isEmpty ? 0 : 1)
    }

    var count: Int { own + fromSubchats.count }

    var body: some View {
        let waiting = chat.transcript.waiting
        let drafts = drafts
        let first = drafts.count
        let asking = waitingProposals
        let device = session.name(of: chat.place)
        VStack(spacing: AitvarasTokens.Space.md) {
            if !suggestions.isEmpty { SuggestedMessages(suggestions: suggestions, draft: session.draft) }
            if let review { ReviewCard(review: review, act: answerReview) }
            ForEach(subchats, id: \.id) { card in
                WorkerStartCard(
                    card: card, count: { drafts.firstIndex(of: card.id).flatMap { waiting.count(of: .below($0)) } },
                    subchat: session.find(chat: card.id)?.chat.title,
                    offer: { session.startOffer(on: $0) }, open: { session.openChat(id: card.id) }
                ) { try await chat.target.decideStart(of: card, $0) }
                .id(card.id)
            }
            ForEach(proposals, id: \.id) { proposal in
                let count: @MainActor () -> String? = {
                    asking.firstIndex(of: proposal.id).flatMap { waiting.count(of: .below(first + $0)) }
                }
                Group {
                    if let connect = proposal.connects {
                        ConnectProposal(
                            proposal: proposal, connect: connect, target: chat.target, settings: session.settings,
                            device: device, count: count)
                    } else {
                        ConfigurationProposalCard(
                            proposal: proposal, target: chat.target, kept: nil, settings: session.settings, device: device,
                            count: count)
                    }
                }
                .id("\(proposal.id) \(proposal.revision)")
            }
            ForEach(Array(signIns.enumerated()), id: \.element.id) { index, server in
                SignInAgainCard(server: server, settings: session.settings) {
                    waiting.count(of: .below(first + asking.count + index))
                }
            }
            ForEach(Array(approvals.enumerated()), id: \.element.id) { index, card in
                ApprovalCardBox(card: card, session: session) {
                    waiting.count(of: .below(first + asking.count + signIns.count + index))
                }
            }
            if !offered.isEmpty {
                let place = own - 1
                ListedServersOffer(
                    servers: offered, count: { waiting.count(of: .below(place)) }, decide: answerOffer)
            }
            ForEach(Array(fromSubchats.enumerated()), id: \.element.id) { index, card in
                SubchatCardBox(card: card, session: session) { waiting.count(of: .below(own + index)) }
            }
            if let outdated {
                OutdatedAgentCard(card: outdated) { answerOutdated(outdated, $0) }
            }
        }
        .frame(maxWidth: RowLayout.columnMax)
        .padding(.horizontal, RowLayout.sideInset)
        .padding(.vertical, AitvarasTokens.Space.s)
        .frame(maxWidth: .infinity)
    }
}
