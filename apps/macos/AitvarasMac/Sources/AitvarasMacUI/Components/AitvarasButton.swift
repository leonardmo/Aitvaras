import AitvarasTokens
import SwiftUI

/// The four button kinds in three sizes (buttons-and-controls.md).
struct AitvarasButtonStyle: ButtonStyle {
    enum Kind: CaseIterable {
        /// The one main action on a surface.
        case primary
        /// The alternatives.
        case secondary
        /// Low-weight actions and icon buttons: no fill until hover.
        case plain
        /// Red text.
        case destructive
        /// The final confirmation of something irreversible: filled red.
        case destructiveConfirm
    }

    enum Size: CaseIterable {
        case sm, md, lg

        var height: CGFloat {
            switch self {
            case .sm: AitvarasTokens.Control.heightSm
            case .md: AitvarasTokens.Control.heightMd
            case .lg: AitvarasTokens.Control.heightLg
            }
        }

        var padding: CGFloat {
            switch self {
            case .sm: AitvarasTokens.Control.paddingSm
            case .md: AitvarasTokens.Control.paddingMd
            case .lg: AitvarasTokens.Control.paddingLg
            }
        }

        var text: CGFloat {
            switch self {
            case .sm: AitvarasTokens.Text.footnote
            case .md: AitvarasTokens.Text.body
            case .lg: AitvarasTokens.Text.title3
            }
        }
    }

    enum Shape {
        case label
        /// Square at the button's height. Needs a tooltip.
        case icon
        /// Send and Stop: a larger capsule.
        case send
    }

    var kind: Kind = .secondary
    var size: Size = .md
    var shape: Shape = .label

    func makeBody(configuration: Configuration) -> some View {
        Face(style: self, configuration: configuration)
    }

    /// A view of its own, since hover and focus need state.
    private struct Face: View {
        let style: AitvarasButtonStyle
        let configuration: Configuration
        @State private var hovering = false
        @Environment(\.isEnabled) private var enabled
        @Environment(\.isFocused) private var focused
        @Environment(\.forcedLook) private var forced
        @Environment(\.nestedRadius) private var nested

        private var look: ControlLook {
            if let forced { return forced }
            if configuration.isPressed { return .pressed }
            if hovering { return .hover }
            return focused ? .focus : .normal
        }

        private var height: CGFloat {
            style.shape == .send ? AitvarasTokens.Composer.sendSize : style.size.height
        }

        private var radius: CGFloat {
            switch style.shape {
            case .send: height / 2
            // Never more than round.
            case .icon: min(nested, height / 2)
            case .label: AitvarasTokens.Radius.sm
            }
        }

        var body: some View {
            configuration.label
                .font(.system(size: style.size.text, weight: AitvarasTokens.FontWeight.medium))
                .lineLimit(1)
                .fixedSize()
                .padding(.horizontal, style.shape == .label ? style.size.padding : 0)
                .frame(width: style.shape == .label ? nil : height, height: height)
                .foregroundStyle(label)
                .background(fill, in: .rect(cornerRadius: radius, style: .continuous))
                .overlay {
                    // Black at 8% is the same as 92% brightness.
                    if enabled && look == .pressed {
                        RoundedRectangle(cornerRadius: radius, style: .continuous).fill(.black.opacity(0.08))
                    }
                }
                .modifier(FocusRing(shown: enabled && (look == .focus || (forced == nil && focused)), radius: radius))
                .contentShape(.rect(cornerRadius: radius))
                .onHover { hovering = $0 }
                .focusEffectDisabled()
                .animation(
                    .timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.fast),
                    value: hovering)
        }

        private var label: Color {
            guard enabled else { return AitvarasTokens.Color.Text.tertiary }
            return switch style.kind {
            case .primary, .destructiveConfirm: AitvarasTokens.Color.Text.onAccent
            case .secondary, .plain: AitvarasTokens.Color.Text.primary
            case .destructive: AitvarasTokens.Color.Accent.destructive
            }
        }

        private var fill: AnyShapeStyle {
            guard enabled else {
                return style.kind == .plain
                    ? AnyShapeStyle(.clear) : AnyShapeStyle(AitvarasTokens.Color.Fill.secondary)
            }
            let raised = look == .hover || look == .pressed
            return switch style.kind {
            case .primary: AnyShapeStyle(LinearGradient(
                gradient: raised
                    ? AitvarasTokens.Color.Accent.primaryHover : AitvarasTokens.Color.Accent.primary,
                startPoint: .leading, endPoint: .trailing))
            case .secondary: AnyShapeStyle(
                raised ? AitvarasTokens.Color.Fill.pressed : AitvarasTokens.Color.Fill.secondary)
            case .plain, .destructive: AnyShapeStyle(
                raised ? AitvarasTokens.Color.Fill.hover : .clear)
            case .destructiveConfirm: AnyShapeStyle(AitvarasTokens.Color.Accent.destructiveFill)
            }
        }
    }
}

extension ButtonStyle where Self == AitvarasButtonStyle {
    static func aitvaras(
        _ kind: AitvarasButtonStyle.Kind = .secondary,
        size: AitvarasButtonStyle.Size = .md,
        shape: AitvarasButtonStyle.Shape = .label
    ) -> Self {
        AitvarasButtonStyle(kind: kind, size: size, shape: shape)
    }
}
