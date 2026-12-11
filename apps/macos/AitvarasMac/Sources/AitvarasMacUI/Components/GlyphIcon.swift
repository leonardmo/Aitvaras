import AitvarasTokens
import SwiftUI

/// A glyph of the fixed set in its 20 pt frame, with the state dot on its
/// corner (shell-and-sidebar.md, "Chat glyph").
struct GlyphIcon: View {
    let glyph: AitvarasGlyph
    var state: DotState = .seen

    init(_ glyph: AitvarasGlyph, state: DotState = .seen) {
        self.glyph = glyph
        self.state = state
    }

    /// A name outside the set shows the fallback.
    init(name: String?, state: DotState = .seen) {
        self.init(name.flatMap(AitvarasGlyph.init(rawValue:)) ?? .fallback, state: state)
    }

    var body: some View {
        Image(systemName: glyph.sfSymbol)
            .font(.system(size: AitvarasTokens.Icon.glyph))
            .foregroundStyle(AitvarasTokens.Color.Text.primary)
            .frame(width: AitvarasTokens.Icon.frameMd, height: AitvarasTokens.Icon.frameMd)
            .overlay(alignment: .bottomTrailing) {
                let dot = StateDot(state: state, small: true)
                // Regular-size dots stick out by a point.
                dot.offset(dot.size > AitvarasTokens.Icon.badgeSm ? CGSize(width: 1, height: 1) : .zero)
            }
            .accessibilityElement(children: .combine)
    }
}
