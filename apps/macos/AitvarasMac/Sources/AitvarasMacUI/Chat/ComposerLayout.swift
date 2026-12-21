import AitvarasTokens
import SwiftUI

/// The composer's editor height, as `design/scripts/composer-size.mjs` has
/// it: it depends only on the room the transcript has, never on whether the
/// chat is new or long.
enum ComposerSize {
    static func editorHeight(content: CGFloat, manual: CGFloat?, transcript: CGFloat) -> CGFloat {
        typealias Token = AitvarasTokens.Composer
        let most = max(Token.editorMin, transcript - Token.transcriptReserve)
        let share = (transcript * AitvarasTokens.ComposerRatio.autoGrow).rounded()
        let grown = min(most, min(Token.autoGrowMax, max(Token.autoGrowMin, share)))
        return min(most, max(Token.editorMin, manual ?? min(content, grown))).rounded()
    }
}

/// How much the composer's row shows; it steps down when there's no room.
enum ComposerFold: CaseIterable {
    case full
    /// Usage and context in the mini capsule.
    case compactUsage
    /// Also the Device, Model and Mode chips in one pill of icons (L4).
    case compactChips
}

/// The composer's row: the chips, a gap, and the usage figures. Nothing in
/// it shrinks; the first layout that fits is shown.
struct ComposerControls<Leading: View, Chips: View, Meters: View>: View {
    @ViewBuilder let leading: Leading
    @ViewBuilder let chips: Chips
    @ViewBuilder let meters: (ComposerFold) -> Meters

    var body: some View {
        ViewThatFits(in: .horizontal) {
            ForEach(ComposerFold.allCases, id: \.self) { fold in
                HStack(spacing: AitvarasTokens.Space.s) {
                    leading
                    if fold == .compactChips {
                        HStack(spacing: 0) { chips }
                            .environment(\.chipInPill, true)
                            .padding(.horizontal, AitvarasTokens.Space.xxs)
                            .frame(height: AitvarasTokens.Control.heightMd)
                            .background(AitvarasTokens.Color.Surface.raised, in: .capsule)
                            .tokenShadow(AitvarasTokens.Shadow.card)
                    } else {
                        chips
                    }
                    Spacer(minLength: 0)
                    meters(fold)
                }
            }
        }
    }
}

extension EnvironmentValues {
    /// Chips with a symbol show only that.
    @Entry var chipLabelsHidden = false
    /// Chips are icons in the composer's compact pill (L4).
    @Entry var chipInPill = false
}

/// The handle that resizes the editor: drag it, or double-click it to let
/// the editor grow with the text again.
struct ComposerGrip: View {
    let height: CGFloat
    @Binding var manual: CGFloat?
    @State private var start: CGFloat?

    var body: some View {
        Capsule()
            .fill(AitvarasTokens.Color.Line.border)
            .frame(width: 36, height: 4)
            .padding(.vertical, 4)
            .padding(.horizontal, AitvarasTokens.Space.lg)
            .contentShape(.rect)
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { drag in
                        let from = start ?? height
                        start = from
                        manual = from - drag.translation.height
                    }
                    .onEnded { _ in
                        start = nil
                        // Past a limit it stopped there.
                        manual = height
                    })
            .simultaneousGesture(TapGesture(count: 2).onEnded { manual = nil })
            .pointerStyle(.frameResize(position: .top))
            .help("Drag to resize; double-click to fit the text")
            .accessibilityHidden(true)
    }
}
