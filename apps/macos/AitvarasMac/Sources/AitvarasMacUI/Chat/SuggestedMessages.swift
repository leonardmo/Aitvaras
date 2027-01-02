import AitvarasTokens
import SwiftUI

/// Next messages the agent suggests, below its last answer
/// (transcript-and-cards.md, "Below the last answer"). A press puts one into
/// the message box and sends nothing.
struct SuggestedMessages: View {
    let suggestions: [String]
    let draft: Draft
    /// A message went out while these stood here. They stay away until the next
    /// answer brings its own: the message box is empty before the chat shows it.
    @State private var spent: [String]?

    /// What shows: nothing while there is something in the message box.
    static func shown(_ suggestions: [String], text: String, attachments: Int, sending: Bool = false) -> [String] {
        text.isEmpty && attachments == 0 && !sending ? suggestions : []
    }

    var body: some View {
        let shows = spent != suggestions && !Self.shown(
            suggestions, text: draft.text, attachments: draft.staged.count, sending: draft.sending).isEmpty
        // Hidden they keep their room: nothing moves when typing starts.
        FlowLayout(spacing: AitvarasTokens.Space.sm) {
            ForEach(suggestions, id: \.self) { text in
                Button { draft.take(suggestion: text) } label: { capsule(text) }
                    .buttonStyle(.plain)
                    .focusable(false)
                    .help("Puts it into the message box")
                    .accessibilityLabel("Suggested message: \(text)")
                    .accessibilityHint("Puts it into the message box")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: draft.sending, initial: true) { _, sending in if sending { spent = suggestions } }
        .opacity(shows ? 1 : 0)
        .allowsHitTesting(shows)
        .accessibilityHidden(!shows)
        .animation(
            Motion.allowsMovement ? .linear(duration: AitvarasTokens.Duration.fast) : nil, value: shows)
    }

    private func capsule(_ text: String) -> some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            Image(systemName: "arrow.down.to.line")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .accessibilityHidden(true)
            Text(verbatim: text)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(.system(size: AitvarasTokens.Text.footnote))
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .padding(.horizontal, AitvarasTokens.Space.md)
        .padding(.vertical, AitvarasTokens.Space.xs)
        .frame(minHeight: AitvarasTokens.Control.heightMd)
        .background(AitvarasTokens.Color.Surface.card, in: shape)
        .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.separator, lineWidth: 0.5) }
        .contentShape(shape)
    }

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous) }
}
