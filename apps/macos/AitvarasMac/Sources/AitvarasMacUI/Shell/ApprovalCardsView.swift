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
            .frame(maxWidth: AitvarasTokens.Chat.size * AitvarasTokens.ChatRatio.columnWidth)
            .padding(AitvarasTokens.Space.lg)
            .frame(maxWidth: .infinity)
        }
        .frame(maxHeight: 360)
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct ApprovalCardBox: View {
    let placed: PlacedCard
    let session: AppSession

    init(card: PlacedCard, session: AppSession) {
        placed = card
        self.session = session
    }

    private var card: ApprovalCardView { placed.card }

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            HStack(spacing: AitvarasTokens.Space.s) {
                Circle()
                    .fill(AitvarasTokens.Color.State.needsYou)
                    .frame(width: AitvarasTokens.Icon.badge, height: AitvarasTokens.Icon.badge)
                Text("Needs you")
                    .foregroundStyle(AitvarasTokens.Color.State.needsYou)
                if let project = card.projectName {
                    Text("· \(project)")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
                if let device = placed.deviceName {
                    Text("· on \(device)")
                        .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .font(.system(size: AitvarasTokens.Text.footnote, weight: .medium))

            Text(card.title)
                .font(.system(size: AitvarasTokens.Text.headline, weight: .semibold))
                .foregroundStyle(AitvarasTokens.Color.Text.primary)
            Text(card.summary)
                .font(.system(size: AitvarasTokens.Text.body))
                .foregroundStyle(AitvarasTokens.Color.Text.primary)

            if let warnings = CommandWarnings.line(card.warnings) {
                Text(warnings)
                    .font(.system(size: AitvarasTokens.Text.footnote, weight: .medium))
                    .foregroundStyle(CommandWarnings.color)
            }

            Text(card.detail)
                .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
                .foregroundStyle(AitvarasTokens.Color.Text.primary)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(AitvarasTokens.Space.md)
                .background(
                    AitvarasTokens.Color.Surface.code,
                    in: .rect(cornerRadius: AitvarasTokens.Radius.sm))

            HStack(spacing: AitvarasTokens.Space.sm) {
                if card.canAllowForProject {
                    Button("Always for this project") {
                        session.approve(placed, forProject: true)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(AitvarasTokens.Color.Text.link)
                }
                Spacer()
                Button("Deny") { session.deny(placed) }
                    .buttonStyle(.bordered)
                Button("Approve") { session.approve(placed, forProject: false) }
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(.regular)
        }
        .padding(AitvarasTokens.Space.lg)
        .background {
            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg)
                .fill(AitvarasTokens.Color.Surface.card)
                .overlay {
                    RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg)
                        .fill(LinearGradient(
                            colors: [
                                AitvarasTokens.Color.State.needsYouCard,
                                AitvarasTokens.Color.State.needsYouCardEnd,
                            ],
                            startPoint: .topLeading, endPoint: .bottomTrailing))
                }
                .shadow(
                    color: AitvarasTokens.Shadow.card.color,
                    radius: AitvarasTokens.Shadow.card.radius,
                    x: AitvarasTokens.Shadow.card.x, y: AitvarasTokens.Shadow.card.y)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel([
            "Needs you: \(card.title). \(card.summary)", CommandWarnings.line(card.warnings),
        ].compactMap(\.self).joined(separator: " "))
    }
}
