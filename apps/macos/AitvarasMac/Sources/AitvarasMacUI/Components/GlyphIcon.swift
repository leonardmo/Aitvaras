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

/// The chat glyphs in a grid; picking one closes it.
struct GlyphPicker: View {
    let selected: AitvarasGlyph?
    let pick: (AitvarasGlyph) -> Void

    private static let columns = Array(
        repeating: GridItem(.fixed(AitvarasTokens.Control.heightMd), spacing: AitvarasTokens.Space.xs), count: 8)

    var body: some View {
        LazyVGrid(columns: Self.columns, spacing: AitvarasTokens.Space.xs) {
            ForEach(AitvarasGlyph.allCases, id: \.self) { glyph in
                Button { pick(glyph) } label: {
                    Image(systemName: glyph.sfSymbol)
                        .font(.system(size: AitvarasTokens.Icon.glyph))
                        .frame(width: AitvarasTokens.Control.heightMd, height: AitvarasTokens.Control.heightMd)
                        .background(
                            glyph == selected ? AitvarasTokens.Color.Surface.selection : .clear,
                            in: .rect(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous))
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help(glyph.rawValue)
                .accessibilityLabel(glyph.rawValue)
                .accessibilityAddTraits(glyph == selected ? .isSelected : [])
            }
        }
        .padding(AitvarasTokens.Space.sm)
        .accessibilityLabel("Glyphs")
    }
}
