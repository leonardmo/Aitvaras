import AitvarasTokens
import SwiftUI

/// A capsule with an optional icon (buttons-and-controls.md, "Chips and
/// pills"). It never shrinks; rows fold instead.
struct Chip: View {
    enum Tone {
        case neutral, risk
        /// Switched on ("Own worktree").
        case on
    }

    let text: String
    var symbol: String?
    var tone: Tone = .neutral
    /// The up-down arrows of a chip that opens a menu.
    var opensMenu = false
    /// A second, quieter part after the text ("Opus" then "High").
    var detail: String?
    /// The detail's own color, for a countdown that turns urgent.
    var detailColor: Color?
    /// Small (22 pt) in headers, medium in the composer.
    var small = false
    @Environment(\.chipLabelsHidden) private var labelHidden
    @Environment(\.chipInPill) private var inPill

    var body: some View {
        if inPill, let symbol {
            // One of the compact pill's icons (L4): no capsule, no arrows.
            Image(systemName: symbol)
                .font(.system(size: AitvarasTokens.Text.body, weight: AitvarasTokens.FontWeight.medium))
                .foregroundStyle(tone == .risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.primary)
                .frame(width: AitvarasTokens.Control.heightMd, height: AitvarasTokens.Control.heightMd)
                .contentShape(.rect)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel([text, detail].compactMap { $0 }.joined(separator: ", "))
        } else {
            capsule
        }
    }

    private var height: CGFloat { small ? AitvarasTokens.Control.heightSm : AitvarasTokens.Control.heightMd }

    private var side: CGFloat { small ? AitvarasTokens.Space.sm : 10 }
    private let markInset = AitvarasTokens.Space.xs

    private var capsule: some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            if let symbol {
                if opensMenu {
                    // In a round tile, concentric with the capsule.
                    Image(systemName: symbol)
                        .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                        .foregroundStyle(label)
                        .frame(width: height - 2 * markInset, height: height - 2 * markInset)
                        .background(
                            tone == .risk ? AitvarasTokens.Color.Risk.fill : AitvarasTokens.Color.Surface.selection,
                            in: .circle)
                        .accessibilityHidden(true)
                } else {
                    Image(systemName: symbol)
                        .foregroundStyle(dim)
                        .accessibilityHidden(true)
                }
            }
            if symbol == nil || !labelHidden {
                Text(text)
                if let detail {
                    Text(detail)
                        .fontWeight(AitvarasTokens.FontWeight.regular)
                        .foregroundStyle(detailColor ?? dim)
                }
            }
            if opensMenu {
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: 9, weight: AitvarasTokens.FontWeight.medium))
                    .foregroundStyle(dim)
                    .accessibilityHidden(true)
            }
        }
        .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
        .monospacedDigit()
        .foregroundStyle(label)
        .lineLimit(1)
        .fixedSize()
        .padding(.leading, opensMenu && symbol != nil ? markInset : side)
        .padding(.trailing, side)
        .frame(height: height)
        .background(fill, in: .capsule)
        // A picker's chip lies on the glass as a solid control.
        .background(opensMenu ? AitvarasTokens.Color.Surface.raised : .clear, in: .capsule)
        .tokenShadow(AitvarasTokens.Shadow.card, visible: opensMenu)
        .overlay {
            if tone == .on {
                // Not a Capsule: its border gets stray lines at both ends.
                RoundedRectangle(cornerRadius: height / 2, style: .circular)
                    .strokeBorder(AitvarasTokens.Color.Line.focus)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([text, detail].compactMap { $0 }.joined(separator: ", "))
    }

    private var label: Color {
        tone == .risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.primary
    }

    private var dim: Color {
        tone == .risk ? AitvarasTokens.Color.Risk.text : AitvarasTokens.Color.Text.secondary
    }

    private var fill: Color {
        switch tone {
        case .neutral: opensMenu ? .clear : AitvarasTokens.Color.Fill.secondary
        case .risk: AitvarasTokens.Color.Risk.fill
        case .on: AitvarasTokens.Color.Surface.selection
        }
    }
}

/// The 32 × 18 pt switch; on is the Dusk gradient.
struct AitvarasSwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Face(configuration: configuration)
    }

    private struct Face: View {
        let configuration: Configuration
        @Environment(\.isEnabled) private var enabled
        @Environment(\.labelsVisibility) private var labels

        var body: some View {
            HStack(spacing: AitvarasTokens.Space.sm) {
                if labels != .hidden { configuration.label }
                Button { configuration.isOn.toggle() } label: {
                    Capsule()
                        .fill(track)
                        .frame(width: 32, height: 18)
                        .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                            Circle()
                                .fill(.white)
                                .frame(width: 14, height: 14)
                                .tokenShadow(AitvarasTokens.Shadow.card)
                                .padding(2)
                        }
                        .contentShape(.capsule)
                }
                .buttonStyle(.plain)
            }
            .opacity(enabled ? 1 : 0.45)
            .animation(Motion.allowsMovement ? AitvarasTokens.Spring.snappy : nil, value: configuration.isOn)
            .accessibilityElement(children: .ignore)
            .accessibilityRepresentation {
                Toggle(isOn: configuration.$isOn) { configuration.label }
            }
        }

        private var track: AnyShapeStyle {
            configuration.isOn
                ? AnyShapeStyle(LinearGradient(
                    gradient: AitvarasTokens.Color.Accent.primary, startPoint: .leading, endPoint: .trailing))
                : AnyShapeStyle(AitvarasTokens.Color.Fill.pressed)
        }
    }
}

extension ToggleStyle where Self == AitvarasSwitchStyle {
    static var aitvaras: AitvarasSwitchStyle { AitvarasSwitchStyle() }
}

/// A few choices side by side; the selected one is raised.
struct SegmentedControl<Value: Hashable>: View {
    let label: String
    let options: [(value: Value, title: String)]
    @Binding var selection: Value
    @Environment(\.isEnabled) private var enabled

    private let inset: CGFloat = 2
    private var radius: CGFloat { AitvarasTokens.Radius.sm }

    var body: some View {
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                Button { selection = option.value } label: {
                    Text(option.title)
                        .font(.system(size: AitvarasTokens.Text.footnote))
                        .foregroundStyle(
                            enabled ? AitvarasTokens.Color.Text.primary : AitvarasTokens.Color.Text.tertiary)
                        .lineLimit(1)
                        .fixedSize()
                        .padding(.horizontal, 10)
                        .frame(height: AitvarasTokens.Control.heightMd - 2 * inset)
                        .background {
                            if option.value == selection {
                                RoundedRectangle(cornerRadius: radius - inset, style: .continuous)
                                    .fill(AitvarasTokens.Color.Surface.content)
                                    .tokenShadow(AitvarasTokens.Shadow.card)
                            }
                        }
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(option.value == selection ? .isSelected : [])
            }
        }
        .padding(inset)
        .background(AitvarasTokens.Color.Fill.secondary, in: .rect(cornerRadius: radius, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
    }
}

extension View {
    func tokenShadow(_ style: AitvarasTokens.ShadowStyle, visible: Bool = true) -> some View {
        shadow(color: visible ? style.color : .clear, radius: style.radius, x: style.x, y: style.y)
    }
}
