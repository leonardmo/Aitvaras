import AitvarasCore
import AitvarasTokens
import SwiftUI

/// What the review card offers, the same in every app (design/turns.json, "reviews").
struct ReviewWords {
    let review: ReviewView

    enum Action: String, CaseIterable {
        case dismiss = "Dismiss", open = "Open", fix = "Fix These", again = "Review Again"
    }

    /// Nothing to fix: the tile is the finished one.
    var finished: Bool { review.state == .clean }

    var actions: [Action] {
        let own: [Action] = switch review.state {
        case .running: [.open]
        case .findings, .answer: [.dismiss, .open, .fix]
        case .clean: [.dismiss, .open]
        case .failed, .stopped: [.dismiss, .open, .again]
        }
        // Its chat may be deleted.
        return review.chat == nil ? own.filter { $0 != .open } : own
    }

    func isOn(_ action: Action) -> Bool { action != .fix || review.canFix }

    /// Above the findings: nobody checked them (D19).
    static let unchecked = "In the reviewer's words, not checked"
}

/// The review of what the chat changed (transcript-and-cards.md, "The review
/// card"). Never amber: nothing waits for the user.
struct ReviewCard: View {
    let review: ReviewView
    let act: @MainActor (ReviewWords.Action) async -> Void
    @State private var acting = false

    private var words: ReviewWords { ReviewWords(review: review) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            CardHead(
                symbol: words.finished ? "checkmark" : "checklist", title: review.headline, subtitle: review.by,
                tone: .quiet, finished: words.finished)
            if hasBody { content }
            CardLine()
            HStack(spacing: AitvarasTokens.Space.sm) {
                Spacer(minLength: 0)
                ForEach(words.actions, id: \.self) { action in
                    Button(action.rawValue) { press(action) }
                        .buttonStyle(.aitvaras(
                            action == .fix || action == .again ? .primary : action == .open ? .secondary : .plain))
                        .disabled(!words.isOn(action))
                        .help(words.isOn(action) ? "" : "Once the chat's turn has ended")
                }
            }
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .padding(.vertical, AitvarasTokens.Space.md)
        }
        .disabled(acting)
        .background { CardSurface(tone: .quiet) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(review.headline)
    }

    private var hasBody: Bool { !review.groups.isEmpty || !review.answer.isEmpty || review.reason != nil }

    private var content: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            if !review.groups.isEmpty || !review.answer.isEmpty {
                Text(ReviewWords.unchecked)
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
            ForEach(review.groups.indices, id: \.self) { index in
                let group = review.groups[index]
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                    Text(group.title)
                        .fontWeight(AitvarasTokens.FontWeight.semibold)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(group.findings.indices, id: \.self) { line in
                        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
                            Text(verbatim: "•")
                                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                                .accessibilityHidden(true)
                            SaidText(blocks: group.findings[line], plain: "").textSelection(.enabled)
                        }
                    }
                }
            }
            if !review.answer.isEmpty { SaidText(blocks: review.answer, plain: "").textSelection(.enabled) }
            if let reason = review.reason {
                Text(verbatim: RequestContent.visible(reason)).foregroundStyle(AitvarasTokens.Color.Text.secondary)
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, AitvarasTokens.Space.lg)
        .padding(.bottom, AitvarasTokens.Space.md)
    }

    private func press(_ action: ReviewWords.Action) {
        guard !acting else { return }
        acting = true
        Task {
            await act(action)
            acting = false
        }
    }
}
