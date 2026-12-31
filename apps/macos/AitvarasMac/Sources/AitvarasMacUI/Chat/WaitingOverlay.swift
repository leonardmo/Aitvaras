import AitvarasCore
import AitvarasTokens
import SwiftUI

/// "1 chat needs you" over the open chat, and the card it opens
/// (transcript-and-cards.md, "From any chat"). It is in the window like
/// everything else, no sheet, so the keyboard stays with the composer.
struct WaitingOverlay: View {
    /// How much of the transcript shows behind an open card.
    static let behind = 0.4

    let session: AppSession

    private var model: WaitingModel { session.waiting }

    var body: some View {
        ZStack(alignment: .top) {
            if let shown = model.view.shown {
                // Beside the card: put it away.
                Color.clear
                    .contentShape(.rect)
                    .onTapGesture { model.close() }
                    .accessibilityHidden(true)
                WaitingPanel(shown: shown, session: session)
                    .id(SubchatCard(shown).identity)
            } else {
                if model.rests {
                    Color.clear
                        .contentShape(.rect)
                        .onTapGesture {}
                        .accessibilityHidden(true)
                }
                if let bar = model.view.bar {
                    WaitingBar(text: bar) { model.open() }
                        .transition(.opacity)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .animation(.linear(duration: AitvarasTokens.Duration.fast), value: model.view.bar == nil)
        .onChange(of: model.view.bar) { _, bar in
            if let bar { AccessibilityNotification.Announcement(bar).post() }
        }
        .onDisappear { model.close() }
    }
}

struct WaitingBar: View {
    let text: String
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                Circle()
                    .fill(LinearGradient(
                        gradient: AitvarasTokens.Gradient.needsYou, startPoint: .topLeading, endPoint: .bottomTrailing))
                    .frame(width: AitvarasTokens.Icon.badge, height: AitvarasTokens.Icon.badge)
                    .accessibilityHidden(true)
                Text(text)
                    .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
                    .foregroundStyle(AitvarasTokens.Color.Text.primary)
            }
            .padding(.horizontal, AitvarasTokens.Control.paddingMd)
            .frame(height: AitvarasTokens.Control.heightMd)
            .background {
                Capsule().fill(LinearGradient(
                    colors: [AitvarasTokens.Color.State.needsYouCard, AitvarasTokens.Color.State.needsYouCardEnd],
                    startPoint: .leading, endPoint: .trailing))
            }
            .glassPanel(radius: AitvarasTokens.Radius.full)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .padding(.top, AitvarasTokens.Space.md)
        .help("Show what it needs")
    }
}

/// The whole card, with the chat and the device it is from.
struct WaitingPanel: View {
    let shown: WaitingShown
    let session: AppSession

    private var model: WaitingModel { session.waiting }

    var body: some View {
        let card = SubchatCard(shown)
        FittingHeight {
            ScrollView { content(card) }.scrollBounceBehavior(.basedOnSize)
        }
        .modifier(WaitingPanelGround())
        .frame(maxWidth: RowLayout.columnMax)
        .padding(AitvarasTokens.Space.lg)
        .onExitCommand { model.close() }
        .accessibilityElement(children: .contain)
    }

    private func content(_ card: SubchatCard) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            WaitingFrom(
                shown: shown, open: { session.select(card.subchat.placed.selection) }, skip: { model.next() },
                close: { model.close() })
            SubchatCardBox(card: card, session: session, count: { nil }, overChat: true, kept: model.inputs(for: card))
                .environment(\.cardTakesAnswer, CardGate { model.takesAnswer(shown.turn) })
                .disabled(!shown.armed)
        }
        .padding(AitvarasTokens.Space.md)
    }
}

/// As high as its scroll view's content, or as there is room for. Always the
/// same view, so what the user entered stays when the room changes.
struct FittingHeight: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let scroll = subviews.first else { return .zero }
        let whole = scroll.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
        return CGSize(width: whole.width, height: min(whole.height, proposal.height ?? .infinity))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// What the panel stands on.
struct WaitingPanelGround: ViewModifier {
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous)
        content
            .background(AitvarasTokens.Color.Surface.content, in: shape)
            .clipShape(shape)
            .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.border, lineWidth: 0.5) }
            .tokenShadow(AitvarasTokens.Shadow.floating)
    }
}

/// The panel's first line.
struct WaitingFrom: View {
    let shown: WaitingShown
    let open: () -> Void
    let skip: () -> Void
    let close: () -> Void

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            Button(action: open) {
                HStack(spacing: AitvarasTokens.Space.xs) {
                    GlyphIcon(name: shown.chat.glyph, state: .needsYou)
                    Text(verbatim: shown.chat.title)
                        .fontWeight(AitvarasTokens.FontWeight.medium)
                        .foregroundStyle(AitvarasTokens.Color.Text.link)
                        .lineLimit(1)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .help("Open the chat")
            Text(verbatim: "on \(shown.deviceName)")
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .lineLimit(1)
                .layoutPriority(1)
            Spacer(minLength: 0)
            if let count = shown.count {
                Text(count).monospacedDigit().foregroundStyle(AitvarasTokens.Color.Text.secondary)
                Button("Skip", action: skip)
                    .buttonStyle(.aitvaras(.plain))
                    .help("Show the next one. This one still waits")
            }
            Button(action: close) { Image(systemName: "xmark") }
                .buttonStyle(.aitvaras(.plain))
                .help("Close. It still waits")
                .accessibilityLabel("Close")
        }
        .font(.system(size: AitvarasTokens.Text.footnote))
    }
}
