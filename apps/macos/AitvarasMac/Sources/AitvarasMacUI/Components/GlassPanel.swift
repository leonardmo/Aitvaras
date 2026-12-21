import AitvarasTokens
import SwiftUI

extension View {
    /// The Liquid Glass of the composer and other floating panels. It
    /// doesn't draw offscreen, so screenshots get the tinted surface.
    func glassPanel(radius: CGFloat = AitvarasTokens.Radius.lg) -> some View {
        modifier(GlassPanel(radius: radius))
    }
}

private struct GlassPanel: ViewModifier {
    let radius: CGFloat
    @Environment(\.drawnOffscreen) private var offscreen

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        if offscreen {
            content
                .background(AitvarasTokens.Color.Surface.card, in: shape)
                .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.separator, lineWidth: 0.5) }
                .tokenShadow(AitvarasTokens.Shadow.floating)
        } else {
            content
                // Over the glass, which turns gray in a background window.
                .background(AitvarasTokens.Color.Surface.glass, in: shape)
                .glassEffect(.regular, in: shape)
                .tokenShadow(AitvarasTokens.Shadow.floating)
        }
    }
}

/// A chip that opens a menu.
struct ChipMenu<Items: View>: View {
    let text: String
    let symbol: String
    var tone: Chip.Tone = .neutral
    var detail: String?
    var detailColor: Color?
    @ViewBuilder let items: Items

    var body: some View {
        Menu { items } label: {
            Chip(text: text, symbol: symbol, tone: tone, opensMenu: true, detail: detail, detailColor: detailColor)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityElement(children: .combine)
        .accessibilityLabel([text, detail].compactMap { $0 }.joined(separator: ", "))
    }
}
