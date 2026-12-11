import AitvarasTokens
import SwiftUI

/// A control's look, so the gallery and the screenshots can show the ones
/// that otherwise need a pointer or the keyboard.
enum ControlLook: String, CaseIterable {
    case normal, hover, pressed, focus
}

extension EnvironmentValues {
    /// Shows a control in this look instead of the one it's really in.
    @Entry var forcedLook: ControlLook? = nil
    /// For the screenshots: loops stand still on their first frame and
    /// materials, which need a real window, become plain surfaces.
    @Entry var drawnOffscreen = false
}

/// The 2 pt ring around a control that has the keyboard focus.
struct FocusRing: ViewModifier {
    let shown: Bool
    let radius: CGFloat

    func body(content: Content) -> some View {
        content.overlay {
            if shown {
                // 2 pt away from the control, so its corner is 2 pt rounder.
                RoundedRectangle(cornerRadius: radius + 3, style: .continuous)
                    .stroke(AitvarasTokens.Color.Line.focus, lineWidth: 2)
                    .padding(-3)
            }
        }
    }
}
