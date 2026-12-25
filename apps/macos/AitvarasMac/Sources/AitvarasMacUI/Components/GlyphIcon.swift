import AitvarasCore
import AitvarasTokens
import SwiftUI

/// A glyph of the fixed set in its 20 pt frame, with the state dot on its
/// corner (shell-and-sidebar.md, "Chat glyph").
struct GlyphIcon: View {
    let glyph: AitvarasGlyph
    var state: DotState = .seen
    /// Says more than the state's name, also on hover.
    var label: String?

    init(_ glyph: AitvarasGlyph, state: DotState = .seen, label: String? = nil) {
        self.glyph = glyph
        self.state = state
        self.label = label
    }

    /// A name outside the set shows the fallback.
    init(name: String?, state: DotState = .seen) {
        self.init(name.flatMap(AitvarasGlyph.init(rawValue:)) ?? .fallback, state: state)
    }

    var body: some View {
        if let label {
            icon.contentShape(.rect).help(label).accessibilityLabel(label)
        } else {
            icon
        }
    }

    private var icon: some View {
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

extension ProjectRow {
    /// An older device's project says none.
    var icon: AitvarasGlyph { AitvarasGlyph(rawValue: glyph) ?? .folder }
}

/// A project's icon: any of the set, or the one Aitvaras picks.
struct ProjectIconPicker: View {
    let project: ProjectRow
    let pick: (AitvarasGlyph?) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            GlyphPicker(selected: project.icon, glyphs: AitvarasGlyph.allCases.filter { $0 != .chat }) { pick($0) }
            Button("Automatic") { pick(nil) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
                .disabled(!project.glyphChosen)
                .help("Aitvaras picks an icon that fits the project")
        }
    }
}

/// The glyphs in a grid; picking one closes it. Without a list of its own it
/// is a chat's: no folder, which would look like a project.
struct GlyphPicker: View {
    let selected: AitvarasGlyph?
    var glyphs = AitvarasGlyph.allCases.filter { $0 != .folder }
    let pick: (AitvarasGlyph) -> Void

    private static let columns = Array(
        repeating: GridItem(.fixed(AitvarasTokens.Control.heightMd), spacing: AitvarasTokens.Space.xs), count: 8)

    var body: some View {
        LazyVGrid(columns: Self.columns, spacing: AitvarasTokens.Space.xs) {
            ForEach(glyphs, id: \.self) { glyph in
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
        .accessibilityLabel("Glyphs")
    }
}
