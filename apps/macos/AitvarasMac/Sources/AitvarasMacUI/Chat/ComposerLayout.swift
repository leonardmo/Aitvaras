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
    /// The Model chip without its effort.
    case noEffort
    /// Also without the account's name. Only now long names are shortened.
    case noAccount
    /// Usage and context in the mini capsule.
    case compactUsage
    /// Also the Device, Model and Mode chips in one pill of icons (L4).
    case compactChips

    /// The usage capsule and the context pill, each by itself.
    var hasWholeUsage: Bool { self != .compactUsage && self != .compactChips }
}

/// The composer's row: the chips, a gap, and the usage figures. The first
/// layout that fits is shown. Long device and model names are shortened, down
/// to `composer.nameMin`, once the effort and the account's name are gone.
struct ComposerControls<Leading: View, Chips: View, Meters: View>: View {
    @ViewBuilder let leading: Leading
    @ViewBuilder let chips: Chips
    @ViewBuilder let meters: (ComposerFold) -> Meters

    var body: some View {
        ViewThatFits(in: .horizontal) {
            ForEach(ComposerFold.allCases, id: \.self) { fold in
                ComposerRow {
                    leading
                    if fold == .compactChips {
                        HStack(spacing: 0) { chips }
                            .environment(\.chipInPill, true)
                            .padding(.horizontal, AitvarasTokens.Space.xxs)
                            .frame(height: AitvarasTokens.Control.heightMd)
                            .background(AitvarasTokens.Color.Fill.secondary, in: .capsule)
                    } else {
                        chips
                            .environment(\.chipNamesShorten, fold != .full && fold != .noEffort)
                            .environment(\.chipEffortHidden, fold != .full)
                            .environment(\.chipAccountHidden, fold != .full && fold != .noEffort)
                    }
                    HStack(spacing: AitvarasTokens.Space.s) { meters(fold) }
                }
            }
        }
    }
}

/// The row's views from the leading edge, the last one at the trailing edge.
/// What is missing is shared by the names in proportion to what each can
/// give. (An `HStack` takes the same from each, and a name already at its
/// least then makes the row too wide.)
private struct ComposerRow: Layout {
    private let spacing = AitvarasTokens.Space.s

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let least = subviews.map { $0.sizeThatFits(.unspecified) }
        let width = least.map(\.width).reduce(0, +) + spacing * CGFloat(max(0, subviews.count - 1))
        return CGSize(width: max(width, proposal.width ?? 0), height: least.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let least = subviews.map { $0.sizeThatFits(.unspecified).width }
        let give = zip(subviews, least).map { view, least in
            max(0, view.sizeThatFits(ProposedViewSize(width: .infinity, height: nil)).width - least)
        }
        let room = max(0, bounds.width - least.reduce(0, +) - spacing * CGFloat(max(0, subviews.count - 1)))
        let share = min(1, room / max(give.reduce(0, +), 1))
        var x = bounds.minX
        for (index, view) in subviews.enumerated() {
            // Half points: whole pixels, and never more than there is.
            let width = share == 1 ? least[index] + give[index] : least[index] + (give[index] * share * 2).rounded(.down) / 2
            let isLast = index == subviews.count - 1
            view.place(
                at: CGPoint(x: isLast ? bounds.maxX - width : x, y: bounds.midY),
                anchor: .leading, proposal: ProposedViewSize(width: width, height: nil))
            x += width + spacing
        }
    }
}

/// A name as wide as it is, or as there is room, but at least `least` wide
/// if it's longer than that. That least is what it asks for, so
/// `ViewThatFits` only gives up a layout when even that doesn't fit.
struct ShortenedName: Layout {
    var least = AitvarasTokens.Composer.nameMin

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let name = subviews.first else { return .zero }
        let whole = name.sizeThatFits(.unspecified)
        let shortest = min(whole.width, least)
        return CGSize(width: min(whole.width, max(shortest, proposal.width ?? shortest)), height: whole.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// Text as wide as it is, but no wider than `width`.
struct AtMost: Layout {
    let width: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let whole = subviews.first?.sizeThatFits(.unspecified) ?? .zero
        return CGSize(width: min(whole.width, width), height: whole.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

extension EnvironmentValues {
    /// Names that may be long (`Chip.shortens`) give way to the row.
    @Entry var chipNamesShorten = false
    /// The Model chip's effort, then its account's name, give way before.
    @Entry var chipEffortHidden = false
    @Entry var chipAccountHidden = false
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
