import AitvarasTokens
import AppKit
import SwiftUI

/// The dragon (design/components/dragon-mark.md): the master from 40 pt up,
/// the head cut below. Ember in brand places such as empty states, gray
/// where nothing is there yet, a template elsewhere.
struct DragonMark: View {
    enum Look { case ember, gray, template }

    var size: CGFloat = 64
    var look: Look = .ember

    var body: some View {
        if let image = Self.image(cut: size < 40) {
            let shape = Image(nsImage: image).resizable().renderingMode(.template).interpolation(.high)
            Group {
                switch look {
                case .ember:
                    LinearGradient(
                        gradient: AitvarasTokens.Gradient.ember, startPoint: .topLeading, endPoint: .bottomTrailing
                    )
                    .mask(shape)
                case .gray:
                    shape.foregroundStyle(AitvarasTokens.Color.Text.tertiary)
                case .template:
                    shape.foregroundStyle(AitvarasTokens.Color.Text.secondary)
                }
            }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
        }
    }

    private static let master = load("mark")
    private static let headCut = load("headCut")

    static func image(cut: Bool) -> NSImage? { cut ? headCut : master }

    private static func load(_ name: String) -> NSImage? {
        guard let url = Bundle.module.url(forResource: name, withExtension: "svg", subdirectory: "Dragon"),
              let image = NSImage(contentsOf: url) else { return nil }
        image.isTemplate = true
        return image
    }
}
